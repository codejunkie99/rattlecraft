//! Evaluates a timeline: what each layer looks like at one moment.
//!
//! The functions here read the document and the timeline and return plain values. They do not
//! touch pixels, so the result for a moment never depends on the moments before it.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::media::Media;
use super::model::{AnimFrame, Clip, Prop, PropValue, TransitionKind, VideoTimeline, Warp};
use super::style::StyleState;
use super::time::{SECOND, Ticks};
use super::transform::Affine;
use crate::rt_core::doc::{Document, LayerKind};

/// The parents of the layers of a document, as indexes.
pub struct Tree {
    parents: Vec<Option<usize>>,
    /// All layers, each parent before its children.
    order: Vec<usize>,
}

impl Tree {
    pub fn new(doc: &Document) -> Tree {
        let index: BTreeMap<u32, usize> = doc.layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
        let mut parents: Vec<Option<usize>> =
            doc.layers.iter().enumerate().map(|(i, l)| index.get(&l.parent_id).copied().filter(|p| *p != i && l.parent_id != 0)).collect();
        // A damaged file can have a circle of parents. Such a layer has no parent.
        let mut depth = vec![0usize; parents.len()];
        for i in 0..parents.len() {
            let (mut p, mut n) = (parents[i], 0);
            while let Some(q) = p {
                n += 1;
                if n > parents.len() {
                    parents[i] = None;
                    n = 0;
                    break;
                }
                p = parents[q];
            }
            depth[i] = n;
        }
        let mut order: Vec<usize> = (0..parents.len()).collect();
        order.sort_by_key(|i| depth[*i]);
        Tree { parents, order }
    }

    pub fn parent(&self, i: usize) -> Option<usize> {
        self.parents[i]
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    /// The sum of the offsets of all groups around a layer.
    pub fn group_offset(&self, i: usize, offset: impl Fn(usize) -> [f64; 2]) -> [f64; 2] {
        let mut sum = [0.0; 2];
        let mut p = self.parents[i];
        while let Some(q) = p {
            let o = offset(q);
            sum = [sum[0] + o[0], sum[1] + o[1]];
            p = self.parents[q];
        }
        sum
    }

    /// True when `i` is inside the group `group`.
    pub fn is_inside(&self, i: usize, group: usize) -> bool {
        let mut p = self.parents[i];
        while let Some(q) = p {
            if q == group {
                return true;
            }
            p = self.parents[q];
        }
        false
    }
}

/// A mix with one color: `amount` = 1 gives only the color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tint {
    pub color: [f64; 3],
    pub amount: f64,
}

impl Tint {
    /// The mix that applies `self` and then `other`.
    fn then(self, other: Tint) -> Tint {
        let amount = 1.0 - (1.0 - self.amount) * (1.0 - other.amount);
        if amount <= 0.0 {
            return self;
        }
        let k = |c: usize| (self.color[c] * self.amount * (1.0 - other.amount) + other.color[c] * other.amount) / amount;
        Tint { color: [k(0), k(1), k(2)], amount }
    }
}

/// The layer above takes part in a cross fade with this layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cover {
    /// Index of the layer above.
    pub layer: usize,
    /// The part of the layer above in the mix, 0 to 1.
    pub weight: f64,
}

/// What one layer looks like at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerView {
    pub visible: bool,
    pub opacity: u8,
    /// `None` means the style in the document.
    pub style: Option<Arc<StyleState>>,
    pub mask_enabled: bool,
    /// Layer pixels to document pixels.
    pub matrix: Affine,
    /// The mask in the document to the mask at this moment.
    pub mask: Affine,
    /// Media id and frame number of a video layer.
    pub media: Option<(u32, usize)>,
    pub warp: Option<Warp>,
    pub tint: Option<Tint>,
    pub cover: Option<Cover>,
}

/// The complete picture at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// In the order of the document layers.
    pub layers: Vec<LayerView>,
    /// Opacity of the finished picture.
    pub opacity: u8,
}

/// The state of a document without a timeline.
pub fn still(doc: &Document) -> Moment {
    let layers = doc
        .layers
        .iter()
        .map(|l| LayerView {
            visible: l.flags.visible,
            opacity: l.opacity,
            style: None,
            mask_enabled: l.flags.mask_enabled,
            matrix: Affine::translate(l.offset_x as f64, l.offset_y as f64),
            mask: Affine::IDENTITY,
            media: None,
            warp: None,
            tint: None,
            cover: None,
        })
        .collect();
    Moment { layers, opacity: 255 }
}

/// A frame of a frame animation.
pub fn frame(doc: &Document, tree: &Tree, f: &AnimFrame) -> Moment {
    let mut m = still(doc);
    m.opacity = f.opacity;
    for (view, layer) in m.layers.iter_mut().zip(&doc.layers) {
        if let Some(s) = f.layers.get(&layer.id) {
            view.visible = s.visible;
            view.opacity = s.opacity;
            view.style = Some(s.style.clone());
            view.matrix = Affine::translate(s.x as f64, s.y as f64);
        }
    }
    hide_children(tree, &mut m.layers);
    m
}

fn hide_children(tree: &Tree, layers: &mut [LayerView]) {
    for &i in tree.order() {
        if tree.parent(i).is_some_and(|p| !layers[p].visible) {
            layers[i].visible = false;
        }
    }
}

/// The values that the document has at one time of a video timeline. The transforms, the clip
/// range and the transitions are not part of them, because a document layer cannot store them.
#[derive(Clone, Debug, PartialEq)]
pub struct DocValues {
    pub visible: bool,
    pub offset: [f64; 2],
    pub opacity: u8,
    pub mask_enabled: bool,
    /// Only for a layer with keyframes for its style.
    pub style: Option<Arc<StyleState>>,
}

fn clip_of(v: &VideoTimeline, id: u32) -> Option<&Clip> {
    v.clips.get(&id).map(|c| &**c)
}

/// A layer with scale or rotation keyframes, or a timeline with this setting, moves in
/// fractions of a pixel. All other layers keep their exact pixels.
fn is_fractional(v: &VideoTimeline, clip: Option<&Clip>) -> bool {
    v.subpixel || clip.is_some_and(|c| c.tracks.contains_key(&Prop::Scale) || c.tracks.contains_key(&Prop::Rotation))
}

fn pair(v: Option<PropValue>) -> Option<[f64; 2]> {
    match v {
        Some(PropValue::Pair(p)) => Some(p),
        _ => None,
    }
}

fn number(v: Option<PropValue>) -> Option<f64> {
    match v {
        Some(PropValue::Number(n)) => Some(n),
        _ => None,
    }
}

fn flag(v: Option<PropValue>) -> Option<bool> {
    match v {
        Some(PropValue::Flag(f)) => Some(f),
        _ => None,
    }
}

pub fn opacity_to_byte(percent: f64) -> u8 {
    (percent * 2.55).round() as u8
}

pub fn opacity_to_percent(byte: u8) -> f64 {
    byte as f64 / 2.55
}

/// The position of each layer inside its group at the time `t`.
fn local_positions(doc: &Document, tree: &Tree, v: &VideoTimeline, t: Ticks) -> Vec<[f64; 2]> {
    let offset = |i: usize| [doc.layers[i].offset_x as f64, doc.layers[i].offset_y as f64];
    (0..doc.layers.len())
        .map(|i| {
            let clip = clip_of(v, doc.layers[i].id);
            match pair(clip.and_then(|c| c.value_at(Prop::Position, t))) {
                Some(p) if is_fractional(v, clip) => p,
                Some(p) => p.map(f64::round),
                None => {
                    let (o, g) = (offset(i), tree.group_offset(i, offset));
                    [o[0] - g[0], o[1] - g[1]]
                }
            }
        })
        .collect()
}

/// The values that belong into the document when the playhead is at `t`.
pub fn doc_values(doc: &Document, tree: &Tree, v: &VideoTimeline, t: Ticks) -> Vec<DocValues> {
    let local = local_positions(doc, tree, v, t);
    doc.layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let clip = clip_of(v, l.id);
            let get = |p: Prop| clip.and_then(|c| c.value_at(p, t));
            let g = tree.group_offset(i, |q| local[q]);
            DocValues {
                visible: flag(get(Prop::Visible)).unwrap_or(l.flags.visible),
                offset: [local[i][0] + g[0], local[i][1] + g[1]],
                opacity: number(get(Prop::Opacity)).map_or(l.opacity, opacity_to_byte),
                mask_enabled: flag(get(Prop::MaskEnabled)).unwrap_or(l.flags.mask_enabled),
                style: match get(Prop::Style) {
                    Some(PropValue::Style(s)) => Some(s),
                    _ => None,
                },
            }
        })
        .collect()
}

/// The fraction of a transition at a distance from the start or the end of its clip.
fn ramp(distance: f64, duration: Ticks) -> f64 {
    if duration <= 0 { 1.0 } else { (distance / duration as f64).clamp(0.0, 1.0) }
}

/// The part of a layer in a cross fade.
#[derive(Clone, Copy)]
enum Role {
    /// The layer is above the other one and has this weight.
    Upper(f64),
    /// The layer is below the other one.
    Lower(Cover),
}

/// Finds the clips that overlap in a cross fade at the time `t`.
///
/// The exact mix of two pictures with the weights `w` and `1 - w` needs a correction for the lower
/// layer, because the layer above already hides a part of it. [`Cover`] has the data for it.
fn cross_fades(doc: &Document, v: &VideoTimeline, t: Ticks, half_frame: f64) -> BTreeMap<usize, Role> {
    let mut roles = BTreeMap::new();
    for pair in v.groups.iter().flat_map(|g| g.layers.windows(2)) {
        let (Some(first), Some(second)) = (clip_of(v, pair[0]), clip_of(v, pair[1])) else { continue };
        let Some(tr) = second.intro.filter(|tr| tr.kind == TransitionKind::CrossFade) else { continue };
        if !first.contains(t) || !second.contains(t) || t >= second.start + tr.duration {
            continue;
        }
        if let (Some(a), Some(b)) = (doc.find_layer_index(pair[0]), doc.find_layer_index(pair[1])) {
            let weight = ramp((t - second.start) as f64 + half_frame, tr.duration);
            let (upper, lower, weight) = if b > a { (b, a, weight) } else { (a, b, 1.0 - weight) };
            roles.insert(upper, Role::Upper(weight));
            roles.insert(lower, Role::Lower(Cover { layer: upper, weight }));
        }
    }
    roles
}

/// The picture of a video timeline at the time `t`. `style_of` gives the style that a layer has
/// in the document.
pub fn video(
    doc: &Document,
    tree: &Tree,
    v: &VideoTimeline,
    media: &BTreeMap<u32, Arc<Media>>,
    style_of: &dyn Fn(usize) -> Arc<StyleState>,
    t: Ticks,
) -> Moment {
    let mut m = still(doc);
    let local = local_positions(doc, tree, v, t);
    let light = pair(v.light.value_at(Prop::GlobalLight, t));
    let half_frame = SECOND as f64 * v.rate.den() as f64 / v.rate.num() as f64 / 2.0;
    let roles = cross_fades(doc, v, t, half_frame);
    let mut world = vec![Affine::IDENTITY; doc.layers.len()];
    for &i in tree.order() {
        let layer = &doc.layers[i];
        let clip = clip_of(v, layer.id);
        let get = |p: Prop| clip.and_then(|c| c.value_at(p, t));
        let parent = tree.parent(i);

        let scale = pair(get(Prop::Scale)).unwrap_or([100.0; 2]);
        let rotation = number(get(Prop::Rotation)).unwrap_or(0.0);
        let own = Affine::translate(local[i][0], local[i][1]);
        let own = if scale == [100.0; 2] && rotation == 0.0 {
            own
        } else {
            let [x, y] = clip.and_then(|c| c.anchor).unwrap_or([layer.pixels.w as f64 / 2.0, layer.pixels.h as f64 / 2.0]);
            own.after(Affine::about(x, y, scale[0] / 100.0, scale[1] / 100.0, rotation))
        };
        world[i] = parent.map_or(own, |p| world[p].after(own));

        let mut tint = parent.and_then(|p| m.layers[p].tint);
        let parent_visible = parent.is_none_or(|p| m.layers[p].visible);
        let view = &mut m.layers[i];
        view.visible = parent_visible && clip.is_none_or(|c| c.contains(t)) && flag(get(Prop::Visible)).unwrap_or(layer.flags.visible);
        view.matrix = world[i];
        view.mask_enabled = flag(get(Prop::MaskEnabled)).unwrap_or(layer.flags.mask_enabled);
        let shift = pair(get(Prop::MaskPosition)).unwrap_or([0.0; 2]);
        let shift = if is_fractional(v, clip) { shift } else { shift.map(f64::round) };
        view.mask = Affine::translate(shift[0], shift[1]);
        if let Some([x, y]) = clip.and_then(|c| c.link_mask) {
            view.mask = view.mask.after(world[i]).after(Affine::translate(-x, -y));
        }
        if let Some(PropValue::Style(s)) = get(Prop::Style) {
            view.style = Some(s);
        }
        if let (Some(PropValue::Warp(w)), LayerKind::Text) = (get(Prop::TextWarp), layer.kind) {
            view.warp = Some(w);
        }
        let mut factor = 1.0;
        match roles.get(&i) {
            Some(Role::Upper(weight)) => factor = *weight,
            Some(Role::Lower(cover)) => view.cover = Some(*cover),
            None => {}
        }
        if let Some(c) = clip {
            view.media = c.media.and_then(|id| Some((id, media.get(&id)?.frame_at(c.source_time(t)))));
            // The center of a frame decides. So a fade in and a fade out are symmetric.
            let from_start = (t - c.start) as f64 + half_frame;
            let to_end = (c.end() - t) as f64 - half_frame;
            for (transition, distance) in [(c.intro, from_start), (c.outro, to_end)] {
                let Some(tr) = transition else { continue };
                let u = ramp(distance, tr.duration);
                match tr.solid() {
                    Some(color) => {
                        let mix = Tint { color: color.map(|x| x as f64), amount: 1.0 - u };
                        tint = Some(tint.map_or(mix, |outer| mix.then(outer)));
                    }
                    None if tr.kind == TransitionKind::CrossFade && roles.contains_key(&i) => {}
                    None => factor *= u,
                }
            }
        }
        view.tint = tint.filter(|x| x.amount > 0.0);
        view.opacity = match number(get(Prop::Opacity)) {
            None if factor == 1.0 => layer.opacity,
            p => opacity_to_byte(p.unwrap_or_else(|| opacity_to_percent(layer.opacity)) * factor),
        };
        if let Some([angle, altitude]) = light {
            let s = view.style.clone().unwrap_or_else(|| style_of(i));
            if s.uses_light() {
                view.style = Some(Arc::new(s.with_light(angle, altitude)));
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::super::interp::Interp;
    use super::super::model::{Key, Track, Transition, VideoGroup};
    use super::super::style;
    use super::super::time::FrameRate;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::doc::Layer;

    const S: Ticks = SECOND;

    /// A document with `n` layers of 10 x 10 pixels. The ids are 1 to `n`.
    fn doc(n: u32) -> Document {
        let mut d = Document::new(100, 80, Rgba8::white());
        for _ in 1..n {
            d.add_layer(Layer::new_raster(0, b"L", 10, 10, Rgba8::black()));
        }
        d
    }

    fn at(d: &Document, v: &VideoTimeline, t: Ticks) -> Moment {
        video(d, &Tree::new(d), v, &BTreeMap::new(), &|_| Arc::default(), t)
    }

    fn timeline(seconds: i64) -> VideoTimeline {
        VideoTimeline::new(FrameRate::default(), seconds * S)
    }

    fn keys(prop: Prop, list: &[(i64, PropValue)]) -> BTreeMap<Prop, Track> {
        let keys = list.iter().map(|(s, v)| Key { time: s * S, value: v.clone(), interp: Interp::Linear });
        BTreeMap::from([(prop, Track::from_keys(keys))])
    }

    #[test]
    fn a_timeline_without_clips_shows_the_document() {
        let mut d = doc(3);
        d.layers[1].offset_x = -7;
        d.layers[2].flags.visible = false;
        d.layers[2].opacity = 99;
        for t in [0, S, 5 * S] {
            assert_eq!(at(&d, &timeline(5), t), still(&d));
        }
    }

    #[test]
    fn a_clip_shows_only_in_its_range() {
        let d = doc(2);
        let mut v = timeline(5);
        *v.clip_mut(2) = Clip::new(S, 2 * S);
        let seen = |t| at(&d, &v, t).layers[1].visible;
        assert_eq!([0, S - 1, S, 3 * S - 1, 3 * S].map(seen), [false, false, true, true, false]);
        assert!(at(&d, &v, 0).layers[0].visible);
    }

    #[test]
    fn positions_are_whole_pixels_and_transforms_keep_the_anchor() {
        let d = doc(2);
        let mut v = timeline(4);
        v.clip_mut(2).tracks = keys(Prop::Position, &[(0, PropValue::Pair([0.0, 0.0])), (3, PropValue::Pair([10.0, -5.0]))]);
        assert_eq!(at(&d, &v, S).layers[1].matrix, Affine::translate(3.0, -2.0));
        v.subpixel = true;
        let m = at(&d, &v, S).layers[1].matrix;
        assert!((m.e - 10.0 / 3.0).abs() < 1e-9 && (m.f + 5.0 / 3.0).abs() < 1e-9);
        let c = v.clip_mut(2);
        c.anchor = Some([5.0, 5.0]);
        c.tracks.extend(keys(Prop::Rotation, &[(0, PropValue::Number(0.0)), (2, PropValue::Number(180.0))]));
        c.tracks.extend(keys(Prop::Scale, &[(0, PropValue::Pair([200.0, 50.0]))]));
        let m = at(&d, &v, S).layers[1].matrix;
        let (x, y) = m.apply(5.0, 5.0);
        assert!((x - 5.0 - 10.0 / 3.0).abs() < 1e-9 && (y - 5.0 + 5.0 / 3.0).abs() < 1e-9, "the anchor only moves");
        let (x2, y2) = m.apply(6.0, 5.0);
        assert!((x2 - x).abs() < 1e-9 && (y2 - y - 2.0).abs() < 1e-9, "90 degrees clockwise at 200 %");
    }

    #[test]
    fn groups_move_and_hide_their_layers() {
        let mut d = doc(4);
        d.layers[3].kind = LayerKind::Group;
        d.layers[1].parent_id = 4;
        d.layers[2].parent_id = 4;
        d.layers[1].offset_x = 20;
        let mut v = timeline(4);
        v.clip_mut(4).tracks = keys(Prop::Position, &[(0, PropValue::Pair([0.0, 0.0])), (4, PropValue::Pair([40.0, 8.0]))]);
        v.clip_mut(3).tracks = keys(Prop::Position, &[(0, PropValue::Pair([1.0, 1.0]))]);
        let m = at(&d, &v, 2 * S);
        assert_eq!(m.layers[1].matrix, Affine::translate(40.0, 4.0));
        assert_eq!(m.layers[2].matrix, Affine::translate(21.0, 5.0));
        // The document at this time has the same offsets, and gives the same picture for other times.
        let values = doc_values(&d, &Tree::new(&d), &v, 2 * S);
        for (l, w) in d.layers.iter_mut().zip(&values) {
            (l.offset_x, l.offset_y) = (w.offset[0] as i32, w.offset[1] as i32);
        }
        assert_eq!((d.layers[1].offset_x, d.layers[2].offset_x, d.layers[3].offset_x), (40, 21, 20));
        assert_eq!(at(&d, &v, 4 * S).layers[1].matrix, Affine::translate(60.0, 8.0));
        v.clip_mut(4).duration = S;
        assert!(!at(&d, &v, 2 * S).layers[1].visible, "the clip of the group is over");
    }

    #[test]
    fn a_circle_of_parents_does_not_stop_the_program() {
        let mut d = doc(3);
        d.layers[0].parent_id = 2;
        d.layers[1].parent_id = 3;
        d.layers[2].parent_id = 1;
        let tree = Tree::new(&d);
        assert_eq!(tree.order().len(), 3);
        assert!((0..3).any(|i| tree.parent(i).is_none()));
        at(&d, &timeline(1), 0);
        d.layers[0].parent_id = 1;
        assert_eq!(Tree::new(&d).parent(0), None, "a layer cannot be its own parent");
        d.layers[0].parent_id = 77;
        assert_eq!(Tree::new(&d).parent(0), None, "an unknown parent");
    }

    #[test]
    fn a_fade_in_and_a_fade_out_are_symmetric() {
        let d = doc(2);
        let mut v = timeline(2);
        let fade = Some(Transition { kind: TransitionKind::Fade, duration: S / 3, color: [0; 3] });
        let c = v.clip_mut(2);
        (c.intro, c.outro) = (fade, fade);
        let o: Vec<u8> = (0..60).map(|n| at(&d, &v, v.rate.frame_start(n)).layers[1].opacity).collect();
        for i in 0..60 {
            assert_eq!(o[i], o[59 - i], "{o:?}");
        }
        assert_eq!((o[0], o[4], o[5], o[10], o[49]), (13, 115, 140, 255, 255));
    }

    #[test]
    fn color_fades_combine() {
        let mut d = doc(3);
        d.layers[2].kind = LayerKind::Group;
        d.layers[1].parent_id = 3;
        let mut v = timeline(1);
        let to = |kind, color| Some(Transition { kind, duration: S, color });
        v.clip_mut(2).intro = to(TransitionKind::White, [0; 3]);
        let m = at(&d, &v, v.rate.frame_start(15) - S / 60);
        let t = m.layers[1].tint.unwrap();
        assert!((t.amount - 0.5).abs() < 1e-9 && t.color == [255.0; 3]);
        v.clip_mut(3).intro = to(TransitionKind::Color, [255, 0, 0]);
        let t = at(&d, &v, v.rate.frame_start(15) - S / 60).layers[1].tint.unwrap();
        // First half white, then half red: 1/4 of the layer, 1/4 white, 1/2 red.
        assert!((t.amount - 0.75).abs() < 1e-9 && (t.color[0] - 255.0).abs() < 1e-9 && (t.color[1] - 85.0).abs() < 1e-9);
        assert_eq!(at(&d, &v, S - 1).layers[1].opacity, 255);
    }

    #[test]
    fn a_cross_fade_gives_both_clips_a_role() {
        let d = doc(3);
        for (first, second) in [(2, 3), (3, 2)] {
            let mut v = timeline(3);
            *v.clip_mut(first) = Clip::new(0, 2 * S);
            *v.clip_mut(second) = Clip::new(S, 2 * S);
            v.clip_mut(second).intro = Some(Transition { kind: TransitionKind::CrossFade, duration: S, color: [0; 3] });
            v.groups.push(VideoGroup { id: 1, name: "G".into(), layers: vec![first, second] });
            let m = at(&d, &v, v.rate.frame_start(40));
            let u = 10.5 / 30.0;
            let upper = if second == 3 { u } else { 1.0 - u };
            assert_eq!(m.layers[2].opacity, (255.0 * upper as f64).round() as u8);
            let cover = m.layers[1].cover.unwrap();
            assert!(cover.layer == 2 && (cover.weight - upper).abs() < 1e-9);
            assert_eq!((m.layers[1].opacity, m.layers[2].cover), (255, None));
            assert_eq!(at(&d, &v, 2 * S).layers[second as usize - 1].opacity, 255);
            // Without the other clip it is a normal fade.
            v.groups.clear();
            assert_eq!(at(&d, &v, v.rate.frame_start(40)).layers[second as usize - 1].opacity, (255.0 * u).round() as u8);
        }
    }

    #[test]
    fn the_light_changes_only_the_layers_that_use_it() {
        let d = doc(2);
        let mut v = timeline(2);
        v.light = Track::from_keys([0, 2].map(|s| Key { time: s * S, value: PropValue::Pair([90.0 * s as f64, 30.0]), interp: Interp::Linear }));
        let lit = Arc::new(style::tests::styled(vec![style::tests::shadow(4.0, 1.0, 0.0)]));
        let m = video(&d, &Tree::new(&d), &v, &BTreeMap::new(), &|i| if i == 1 { lit.clone() } else { Arc::default() }, S);
        assert_eq!(m.layers[0].style, None);
        assert_eq!(m.layers[1].style.as_ref().unwrap().style.as_ref().unwrap().drop_shadows[0].angle_deg, 90.0);
    }

    #[test]
    fn a_linked_mask_follows_the_layer() {
        let mut d = doc(2);
        d.layers[1].offset_x = 4;
        let mut v = timeline(2);
        let c = v.clip_mut(2);
        c.tracks = keys(Prop::Position, &[(0, PropValue::Pair([4.0, 0.0])), (2, PropValue::Pair([24.0, 10.0]))]);
        c.tracks.extend(keys(Prop::MaskPosition, &[(0, PropValue::Pair([0.0, 3.0]))]));
        assert_eq!(at(&d, &v, S).layers[1].mask, Affine::translate(0.0, 3.0), "not linked");
        v.clip_mut(2).link_mask = Some([4.0, 0.0]);
        assert_eq!(at(&d, &v, 0).layers[1].mask, Affine::translate(0.0, 3.0));
        assert_eq!(at(&d, &v, S).layers[1].mask, Affine::translate(10.0, 8.0));
    }

    #[test]
    fn frames_use_their_own_state_for_each_layer() {
        use super::super::model::{Dispose, LayerState};
        let mut d = doc(3);
        d.layers[2].kind = LayerKind::Group;
        d.layers[1].parent_id = 3;
        let state = |visible, x| LayerState { visible, x, y: 2, opacity: 100, style: Arc::default() };
        let mut f = AnimFrame {
            id: 1,
            name: String::new(),
            delay: 1,
            dispose: Dispose::Auto,
            opacity: 200,
            layers: BTreeMap::from([(2, state(true, 9)), (3, state(true, 0)), (77, state(true, 0))]),
        };
        let m = frame(&d, &Tree::new(&d), &f);
        assert_eq!((m.opacity, m.layers.len()), (200, 3));
        assert_eq!((m.layers[1].matrix, m.layers[1].opacity, m.layers[1].visible), (Affine::translate(9.0, 2.0), 100, true));
        assert_eq!(m.layers[0], still(&d).layers[0], "a layer without a state");
        f.layers.insert(3, state(false, 0));
        assert!(!frame(&d, &Tree::new(&d), &f).layers[1].visible, "the group is hidden");
    }
}
