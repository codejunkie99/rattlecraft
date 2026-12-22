//! The timeline below the stage: keyframes, clips and sound, or the frames of an animation.
//!
//! The engine keeps the timeline (`studio5::motion`). This file draws it and changes it with `state::edit` (one undo
//! step) and `state::select` (the playhead, no undo step). A drag starts from a copy of the timeline at its first event, so
//! the result depends only on the distance to the start of the drag.
//!
//! Play moves the playhead with the clock of the framework ([`tick`]). A picture that takes longer than one frame is
//! drawn later, but the playhead stays at the correct time. The framework has no sound output, so a program of the system
//! plays the mixed sound as a temporary WAV file ([`SoundOutput`]).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::doc::{Layer, LayerKind};
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::motion::audio::{AudioClip, Sound, waveform};
use rattlecraft_engine::studio5::motion::eval::{Tree, opacity_to_percent};
use rattlecraft_engine::studio5::motion::interp::Interp;
use rattlecraft_engine::studio5::motion::model::{AnimFrame, Clip, FrameAnimation, Key, Prop, PropValue, Timeline, VideoTimeline, Warp, WarpKind};
use rattlecraft_engine::studio5::motion::render::{At, render_frame, render_frames};
use rattlecraft_engine::studio5::motion::style::StyleState;
use rattlecraft_engine::studio5::motion::time::{FrameRate, MAX_TIME, SECOND, Ticks, from_seconds, to_seconds};
use rattlecraft_engine::studio5::motion::{self, audio, frames, state, video};
use rune::{Cursor, Drag, El, Icon, Key as KeyName, KeyEvent, LineCap, Phase, Pixels, Shape, SurfaceFit, TextEdit, Tx, WheelEvent, col, el, icon, row, text};
use rune_kit::TextInput;
use serde_json::json;

use crate::app::AppState;
use crate::geometry::Rect;
use crate::layers;
use crate::render::surface_pixels;
use crate::tools::input::key_name;
use crate::ui::kit::{Button, Edit, Look, Ui, alpha, scroll};
use crate::ui::number::Num;
use crate::ui::tokens::*;
use crate::ui::{Bar, icons, measure};

const BAR_H: f32 = 36.0;
const RULER_H: f32 = 28.0;
const ROW: f32 = 24.0;
/// The column with names and values.
const LEFT: f32 = 312.0;
/// Free space before the time 0, so that the playhead and a keyframe at the start stay visible.
const PAD_X: f32 = 10.0;
const SCROLL_H: f32 = 10.0;
/// Distance in pixels at which the pointer still takes a handle or a keyframe.
const REACH: f32 = 7.0;
const EASE: &str = "tl-ease";
const TWEEN: &str = "tl-tween";
const HELP: &str = "tl-help";
/// Memory limit of the pictures for the playhead.
const PICTURES_LIMIT: usize = 384 << 20;
/// The longest sound of one pass of the playback. The complete mix is in memory while its file is written.
const SOUND_LIMIT: Ticks = 600 * SECOND;

const FRAME_W: f32 = 104.0;
const FRAME_H: f32 = 80.0;
const FRAME_STEP: f32 = FRAME_W + 14.0;

const LIMIT_TEXT: &str = "Play shows the work area at its real speed. If a picture takes longer than one frame, the panel leaves frames out, \
     and the second pass is smooth. Drag the playhead to see one moment. Use Render video to write a file.";

static STOPWATCH: Icon = Icon {
    name: "stopwatch",
    view: 24.0,
    body: "<circle cx=\"12\" cy=\"13.5\" r=\"7\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\"/><path d=\"M12 13.5V9.5M10 3.5h4M12 3.5v3M17.5 6.5l1.5 1.5\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
};
static FIRST: Icon = Icon {
    name: "first-frame",
    view: 24.0,
    body: "<path d=\"M19.5 6v12L13 12l6.5-6ZM12 6v12l-6.5-6L12 6ZM4 6v12\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
};
static LAST: Icon = Icon {
    name: "last-frame",
    view: 24.0,
    body: "<path d=\"M4.5 6v12l6.5-6-6.5-6ZM12 6v12l6.5-6L12 6ZM20 6v12\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
};

/// A keyframe. The time is the source time of the clip, so it does not change when the clip moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRef {
    pub layer: u32,
    pub prop: Prop,
    pub time: Ticks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Start,
    Body,
    End,
}

/// What a drag changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Playhead,
    Work(Part),
    Clip(u32, Part),
    Sound(u32, Part),
    /// The selected keyframes. The value is the keyframe below the pointer.
    Keys(KeyRef),
    /// Selects the keyframes of one row from this position on.
    Range(f32),
    /// A frame that gets another place.
    Frame(usize),
    /// The view of the timeline, with the start value.
    Scroll(f64),
    Curve(usize),
}

#[derive(Clone, Copy, Debug)]
struct Grab {
    what: What,
    moved: f32,
    /// The pointer moved enough to be a drag.
    live: bool,
    /// Ticks for one pixel at the start of the drag.
    per_px: f64,
}

/// Pictures that the panel draws one time and uses again.
#[derive(Default)]
struct Pictures {
    /// The revision that `moments` and `thumbs` belong to.
    revision: u64,
    clock: u64,
    bytes: usize,
    moments: HashMap<Ticks, (u64, Arc<Surface>)>,
    thumbs: HashMap<u32, (Arc<AnimFrame>, Pixels)>,
}

impl Pictures {
    fn clear(&mut self) {
        *self = Pictures { revision: self.revision, clock: self.clock, ..Default::default() };
    }

    fn put(&mut self, t: Ticks, s: Arc<Surface>) {
        self.clock += 1;
        self.bytes += s.data.len();
        if let Some((_, old)) = self.moments.insert(t, (self.clock, s)) {
            self.bytes -= old.data.len();
        }
        while self.bytes > PICTURES_LIMIT && self.moments.len() > 1 {
            let Some(oldest) = self.moments.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| *k) else { break };
            if let Some((_, old)) = self.moments.remove(&oldest) {
                self.bytes -= old.data.len();
            }
        }
    }

    fn get(&mut self, t: Ticks) -> Option<Arc<Surface>> {
        self.clock += 1;
        let clock = self.clock;
        self.moments.get_mut(&t).map(|(used, s)| {
            *used = clock;
            s.clone()
        })
    }
}

pub struct State {
    /// Layers that show their properties.
    pub open: HashSet<u32>,
    pub selected: Vec<KeyRef>,
    /// 0 shows the complete timeline, 1 shows single frames.
    zoom: f32,
    /// The time at the left edge, in ticks.
    scroll: f64,
    /// Position of the row of frames in pixels.
    strip: f32,
    /// Without a timeline: the type that the button creates.
    want_frames: bool,
    tween_count: f32,
    /// The path in the window that writes the timeline to a file. A text field needs a place that is always there.
    pub file_name: TextEdit,
    grab: Option<Grab>,
    /// The timeline and the selected keyframes at the start of a gesture.
    base: Option<motion::State>,
    start_keys: Vec<KeyRef>,
    last_press: Option<(KeyRef, Instant)>,
    playing: Option<Playing>,
    sound: Option<SoundOutput>,
    /// The address of the pixels that this panel put on the stage. 0 means that it put nothing there.
    shown: usize,
    pictures: RefCell<Pictures>,
    /// Waveforms by sound, offset, duration and brightness of the interface.
    waves: RefCell<HashMap<(u32, Ticks, Ticks, bool), Option<Pixels>>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: HashSet::new(),
            selected: Vec::new(),
            zoom: 0.0,
            scroll: 0.0,
            strip: 0.0,
            want_frames: false,
            tween_count: 5.0,
            file_name: TextEdit::new(""),
            grab: None,
            base: None,
            start_keys: Vec::new(),
            last_press: None,
            playing: None,
            sound: None,
            shown: 0,
            pictures: RefCell::default(),
            waves: RefCell::default(),
        }
    }
}

// ---- Changes ----

/// One change of the timeline as one undo step. The person sees an error.
fn edit(st: &mut AppState, label: &str, f: impl FnOnce(&mut motion::State, &StudioSession) -> Result<(), String>) -> bool {
    stop_play(st);
    st.commit_typing();
    let result = state::edit(st.session_mut(), label, f);
    st.touch();
    if let Err(e) = result {
        st.error(e);
        return false;
    }
    true
}

/// A change from a drag or a number field. All changes from `Begin` to `End` make one undo step.
fn gesture(st: &mut AppState, label: &str, phase: Edit, f: impl FnOnce(&mut motion::State, &StudioSession) -> Result<(), String>) {
    if phase == Edit::Begin {
        stop_play(st);
        let base = st.session().v5.motion.synced(st.session());
        st.panels.timeline.base = Some(base);
        st.edit(label, phase, false, |_| {});
        return;
    }
    let Some(mut next) = st.panels.timeline.base.clone() else { return };
    let result = f(&mut next, st.session());
    let now = &st.session().v5.motion;
    let changed = result.is_ok() && (next.timeline != now.timeline || next.audio != now.audio);
    st.edit(label, phase, changed, |s| {
        s.v5.motion = next;
        state::show(s);
    });
    if phase == Edit::End {
        st.panels.timeline.base = None;
        if let Err(e) = result {
            st.error(e);
        }
    }
}

/// The timeline with the edits that a person made in the document since the last command.
fn synced(st: &AppState) -> motion::State {
    st.session().v5.motion.synced(st.session())
}

fn frame_length(v: &VideoTimeline) -> Ticks {
    v.rate.frame_start(1)
}

/// The start of the nearest frame that the timeline has.
fn snap(v: &VideoTimeline, t: Ticks) -> Ticks {
    v.rate.frame_start(v.rate.nearest_frame(t).clamp(0, (v.frame_count() - 1).max(0)))
}

/// Moves the playhead. The document shows the new moment. This is not an undo step.
pub fn go(st: &mut AppState, t: Ticks) {
    let known = st.panels.timeline.pictures.borrow().revision == st.revision;
    let result = state::select(st.session_mut(), |m| {
        let v = m.video_mut()?;
        v.current = snap(v, t);
        Ok(v.current)
    });
    st.touch();
    match result {
        Ok(_) => {
            if known {
                st.panels.timeline.pictures.borrow_mut().revision = st.revision;
            }
            follow(st);
        }
        Err(e) => st.error(e),
    }
}

/// Shows another frame of a frame animation.
pub fn go_frame(st: &mut AppState, index: usize) {
    let known = st.panels.timeline.pictures.borrow().revision == st.revision;
    let result = state::select(st.session_mut(), |m| {
        let a = m.frames_mut()?;
        a.active = index.min(a.frames.len().saturating_sub(1));
        Ok(a.active)
    });
    st.touch();
    match result {
        Ok(i) => {
            if known {
                st.panels.timeline.pictures.borrow_mut().revision = st.revision;
            }
            let w = area(st).w;
            let x = i as f32 * FRAME_STEP;
            let strip = &mut st.panels.timeline.strip;
            // In a very narrow window the start of the frame is more important than its end.
            *strip = strip.clamp((x + FRAME_STEP + 2.0 * size::PAD - w).clamp(0.0, x), x);
        }
        Err(e) => st.error(e),
    }
}

/// Scrolls the time area so that the playhead stays visible.
fn follow(st: &mut AppState) {
    let Timeline::Video(v) = &st.session().v5.motion.timeline else { return };
    let sc = Scale::new(st, v);
    let x = sc.x(v.current);
    let shift = if x < PAD_X { x - PAD_X } else { (x - (sc.w - PAD_X)).max(0.0) };
    if shift != 0.0 {
        st.panels.timeline.scroll = (sc.start + shift as f64 * sc.per_px).max(0.0);
    }
}

/// True when the document alone cannot show a moment: scale, rotation, clips, transitions and warps are not layer values.
fn needs_drawing(v: &VideoTimeline) -> bool {
    v.subpixel
        || v.clips.values().any(|c| {
            c.media.is_some()
                || c.intro.is_some()
                || c.outro.is_some()
                || c.start > 0
                || c.end() < v.duration
                || c.tracks.keys().any(|p| matches!(p, Prop::Scale | Prop::Rotation | Prop::TextWarp | Prop::MaskPosition))
        })
}

/// The picture at the playhead when the document alone cannot show it. The stage uses it instead of the composite.
pub fn stage_picture(st: &AppState) -> Option<Arc<Surface>> {
    let Timeline::Video(v) = &st.session().v5.motion.timeline else { return None };
    if !st.timeline_open || st.home || !needs_drawing(v) {
        return None;
    }
    moment(st, v.current)
}

/// Draws the moment `t` in the size of the document, or takes it from the cache.
fn moment(st: &AppState, t: Ticks) -> Option<Arc<Surface>> {
    let mut p = st.panels.timeline.pictures.borrow_mut();
    if p.revision != st.revision {
        p.clear();
        p.revision = st.revision;
    }
    if let Some(s) = p.get(t) {
        return Some(s);
    }
    drop(p);
    let s = Arc::new(render_frame(st.session(), At::Time(t), 1.0).ok()?);
    keep(st, t, s.clone());
    Some(s)
}

/// Keeps a picture for the next time that the playhead is there.
fn keep(st: &AppState, t: Ticks, s: Arc<Surface>) {
    let mut p = st.panels.timeline.pictures.borrow_mut();
    if p.revision != st.revision {
        p.clear();
        p.revision = st.revision;
    }
    // A loop that is longer than the memory must not remove the pictures that the next pass needs first.
    if !is_playing(st) || p.bytes + s.data.len() <= PICTURES_LIMIT {
        p.put(t, s);
    }
}

/// Moves the playhead during a drag, and shows the exact picture of the moment on the stage.
fn scrub(st: &mut AppState, t: Ticks) {
    go(st, t);
    if st.dialog.is_some() {
        return;
    }
    let picture = match &st.session().v5.motion.timeline {
        Timeline::Video(v) => {
            let ready = st.panels.timeline.pictures.borrow().moments.contains_key(&v.current);
            if ready || needs_drawing(v) {
                moment(st, v.current)
            } else if is_playing(st) {
                // The document alone is correct here. The picture stays for the next pass.
                let s = Arc::new(st.session().composite_rgba());
                keep(st, v.current, s.clone());
                Some(s)
            } else {
                None
            }
        }
        _ => None,
    };
    let picture = picture.map(|s| s.clone_surface());
    st.panels.timeline.shown = picture.as_ref().map_or(0, |s| s.data.as_ptr() as usize);
    st.override_view = picture;
}

/// The end of a movement of the playhead: the stage shows the document again. A window that is open now can have its own
/// picture on the stage. That one stays.
fn rest(st: &mut AppState) {
    let shown = std::mem::take(&mut st.panels.timeline.shown);
    if shown != 0 && st.override_view.as_ref().is_some_and(|s| s.data.as_ptr() as usize == shown) {
        st.override_view = None;
        let known = st.panels.timeline.pictures.borrow().revision == st.revision;
        st.touch();
        if known {
            st.panels.timeline.pictures.borrow_mut().revision = st.revision;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    First,
    Back,
    Forward,
    Last,
}

/// The buttons beside the play button.
pub fn jump(st: &mut AppState, to: Jump) {
    stop_play(st);
    let m = synced(st);
    match &m.timeline {
        Timeline::None => {}
        Timeline::Video(v) => {
            let step = frame_length(v);
            let last = v.rate.frame_start((v.frame_count() - 1).max(0));
            let t = match to {
                Jump::First => 0,
                Jump::Last => last,
                // With the loop on, the step after the last frame of the work area is its first frame.
                Jump::Forward if v.plays == 0 && v.current + step >= v.work.1 => v.work.0,
                Jump::Back if v.plays == 0 && v.current <= v.work.0 => v.work.1 - step,
                Jump::Forward => v.rate.frame_start(v.rate.frame_at(v.current) + 1).min(last),
                Jump::Back => v.rate.frame_start((v.rate.frame_at(v.current) - 1).max(0)),
            };
            go(st, t);
        }
        Timeline::Frames(a) => {
            let n = a.frames.len().max(1);
            let i = match to {
                Jump::First => 0,
                Jump::Last => n - 1,
                Jump::Forward if a.plays == 0 => (a.active + 1) % n,
                Jump::Back if a.plays == 0 => (a.active + n - 1) % n,
                Jump::Forward => a.active + 1,
                Jump::Back => a.active.saturating_sub(1),
            };
            go_frame(st, i);
        }
    }
}

/// A playback that runs.
#[derive(Clone, Copy, Debug)]
struct Playing {
    /// The time of the framework at the first frame.
    started: Option<f64>,
    /// The distance of the playhead from the start of the played area at this time.
    from: Ticks,
    /// The document and its state. The playback ends when a person edits it or selects another document.
    document: (usize, u64),
}

/// The time that a frame of an animation is visible. A frame without a duration has 0.1 s, the same as in a browser.
fn visible_time(f: &AnimFrame) -> Ticks {
    if f.delay <= SECOND / 100 { SECOND / 10 } else { f.delay }
}

/// The played area: its start, its length and the number of repeats. 0 repeats means forever.
fn played(m: &motion::State) -> Option<(Ticks, Ticks, u32)> {
    match &m.timeline {
        Timeline::Video(v) => Some((v.work.0, (v.work.1 - v.work.0).max(1), v.plays)),
        Timeline::Frames(a) => Some((0, a.frames.iter().map(|f| visible_time(f)).sum::<Ticks>().max(1), a.plays)),
        Timeline::None => None,
    }
}

pub fn is_playing(st: &AppState) -> bool {
    st.panels.timeline.playing.is_some()
}

/// Starts the playback, or stops it.
pub fn toggle_play(st: &mut AppState) {
    if stop_play(st) {
        return;
    }
    st.commit_typing();
    let m = synced(st);
    let Some((start, length, repeats)) = played(&m) else { return };
    let from = match &m.timeline {
        Timeline::Video(v) => v.current - start,
        Timeline::Frames(a) => a.frames.iter().take(a.active).map(|f| visible_time(f)).sum(),
        Timeline::None => 0,
    };
    // At the last frame the playback starts again.
    let last = match &m.timeline {
        Timeline::Video(v) => length - frame_length(v),
        Timeline::Frames(a) => length - a.frames.last().map_or(0, |f| visible_time(f)),
        Timeline::None => length,
    };
    let from = if (0..last).contains(&from) { from } else { 0 };
    // Without a window (tests and scenes) nobody listens.
    st.panels.timeline.sound = if st.headless { None } else { SoundOutput::new(&m, start + from, (start, start + length), repeats != 1) };
    st.panels.timeline.playing = Some(Playing { started: None, from, document: (st.active, st.session().revision()) });
}

/// The result is false if nothing plays.
pub fn stop_play(st: &mut AppState) -> bool {
    let playing = st.panels.timeline.playing.take().is_some();
    st.panels.timeline.sound = None;
    if playing {
        rest(st);
    }
    playing
}

/// One step of the playback. `now` is the clock of the framework in seconds. The result is the time to the next frame, or
/// `None` if nothing plays.
pub fn tick(st: &mut AppState, now: f64) -> Option<Duration> {
    let begin = Instant::now();
    let Playing { started, from, document } = st.panels.timeline.playing?;
    let away = st.home || !st.timeline_open || st.dialog.is_some() || document != (st.active, st.session().revision());
    // A drag on the stage or on a slider, and a text that a person types, need a document that does not move.
    let busy = away || st.controls.typing.is_some() || st.is_typing_text() || st.gesture_active();
    let m = synced(st);
    let Some((start, length, repeats)) = played(&m).filter(|_| !busy) else {
        stop_play(st);
        return None;
    };
    if started.is_none() && !sound_is_ready(st) {
        return Some(Duration::from_millis(15));
    }
    let started = started.unwrap_or(now);
    st.panels.timeline.playing = Some(Playing { started: Some(started), from, document });
    let at = from + ((now - started).max(0.0) * SECOND as f64) as Ticks;
    let done = repeats != 0 && at / length >= repeats as Ticks;
    if !done {
        play_sound(st, at / length);
    }
    let at = if done { length - 1 } else { at % length };
    let next = match &m.timeline {
        Timeline::Video(v) => {
            let frame = v.rate.frame_at(start + at);
            let t = v.rate.frame_start(frame);
            if t != v.current {
                scrub(st, t);
            }
            v.rate.frame_start(frame + 1) - start
        }
        Timeline::Frames(a) => {
            let mut end = 0;
            let i = a.frames.iter().position(|f| {
                end += visible_time(f);
                at < end
            });
            let i = i.unwrap_or(a.frames.len().saturating_sub(1));
            if i != a.active {
                go_frame(st, i);
            }
            end
        }
        Timeline::None => return None,
    };
    if done {
        stop_play(st);
        return None;
    }
    // The time that the picture needed is a part of the frame. The limit keeps the window usable when pictures are slow.
    let rest = to_seconds(next - at) - begin.elapsed().as_secs_f64();
    Some(Duration::from_secs_f64(rest.clamp(0.004, 1.0)))
}

// ---- Sound of the playback ----

/// The mixed sound of the played area in temporary files. The files disappear with this value.
struct Mix {
    /// From the playhead to the end of the area, for the first pass.
    first: PathBuf,
    /// The complete area, for the next passes.
    again: PathBuf,
}

impl Drop for Mix {
    fn drop(&mut self) {
        for f in [&self.first, &self.again] {
            // The two names can be the same file. Then the second call finds nothing.
            let _ = std::fs::remove_file(f);
        }
    }
}

/// The sound of a playback that runs. The sound stops when this value disappears.
struct SoundOutput {
    /// Gives the files when they are ready. Long sounds take time, so a thread writes them.
    wait: Option<Receiver<Result<Mix, String>>>,
    mix: Option<Mix>,
    player: Option<Child>,
    /// The pass that the player has.
    pass: Option<Ticks>,
}

impl Drop for SoundOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

impl SoundOutput {
    /// The result is `None` if the area has no sound that a person can hear.
    fn new(m: &motion::State, at: Ticks, area: (Ticks, Ticks), more_passes: bool) -> Option<Self> {
        if !m.audio.iter().any(|c| !c.mute && c.start < area.1 && c.start + c.duration > area.0) {
            return None;
        }
        let m = m.clone();
        let (send, wait) = channel();
        std::thread::spawn(move || {
            // Nobody takes the files if the playback stopped before they are ready. Then they disappear here.
            let _ = send.send(mix_area(&m, at, area, more_passes));
        });
        Some(Self { wait: Some(wait), mix: None, player: None, pass: None })
    }

    fn stop(&mut self) {
        if let Some(mut p) = self.player.take() {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}

fn mix_area(m: &motion::State, at: Ticks, area: (Ticks, Ticks), more_passes: bool) -> Result<Mix, String> {
    let first = write_sound(m, at, area.1)?;
    let mut mix = Mix { again: first.clone(), first };
    if more_passes && at != area.0 {
        mix.again = write_sound(m, area.0, area.1)?;
    }
    Ok(mix)
}

fn write_sound(m: &motion::State, from: Ticks, to: Ticks) -> Result<PathBuf, String> {
    const RATE: u32 = 48_000;
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let mut samples = audio::mix(m, from, to.min(from + SOUND_LIMIT), RATE)?;
    audio::limit(&mut samples, 2, RATE, 0.989);
    let bytes = audio::write_wav(&samples, RATE, 2, audio::Format::I16, true)?;
    let file = std::env::temp_dir().join(format!("rattlecraft-sound-{}-{}.wav", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    // A new file only: a link with this name in the shared folder must not lead to another file.
    let written = std::fs::File::create_new(&file).and_then(|mut f| {
        f.write_all(&bytes).inspect_err(|_| {
            let _ = std::fs::remove_file(&file);
        })
    });
    written.map(|()| file).map_err(|e| format!("The sound cannot play, because its file could not be written: {e}"))
}

/// True when the playback can start: there is no sound, or its files are ready.
fn sound_is_ready(st: &mut AppState) -> bool {
    let Some(out) = &mut st.panels.timeline.sound else { return true };
    let Some(wait) = &out.wait else { return true };
    match wait.try_recv() {
        Err(TryRecvError::Empty) => return false,
        Ok(Ok(mix)) => (out.mix, out.wait) = (Some(mix), None),
        // The pictures play without the sound.
        Ok(Err(e)) => {
            st.panels.timeline.sound = None;
            st.error(e);
        }
        Err(TryRecvError::Disconnected) => st.panels.timeline.sound = None,
    }
    true
}

/// Starts the sound of a pass, if it does not play now.
fn play_sound(st: &mut AppState, pass: Ticks) {
    let Some(out) = &mut st.panels.timeline.sound else { return };
    if out.pass == Some(pass) {
        return;
    }
    out.stop();
    out.pass = Some(pass);
    let Some(mix) = &out.mix else { return };
    out.player = start_player(if pass == 0 { &mix.first } else { &mix.again });
    if out.player.is_none() {
        st.panels.timeline.sound = None;
        st.info("No program on this computer can play the sound. On Linux, install PipeWire, PulseAudio, the ALSA tools or ffmpeg.");
    }
}

fn start_player(file: &Path) -> Option<Child> {
    players(file).into_iter().find_map(|mut c| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok())
}

/// The programs that can play a WAV file. The first one that starts is used. `paplay` is before `pw-play`, because a system
/// with PulseAudio can have a PipeWire that has no loudspeaker.
#[cfg(windows)]
fn players(file: &Path) -> Vec<Command> {
    use std::os::windows::process::CommandExt;
    // The path goes through the environment, so that its signs have no meaning for the script. The flag avoids a console.
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-Command", "(New-Object Media.SoundPlayer $env:RATTLECRAFT_SOUND).PlaySync()"]);
    c.env("RATTLECRAFT_SOUND", file).creation_flags(0x0800_0000);
    vec![c]
}

#[cfg(target_os = "macos")]
fn players(file: &Path) -> Vec<Command> {
    let mut c = Command::new("afplay");
    c.arg(file);
    vec![c]
}

#[cfg(not(any(windows, target_os = "macos")))]
fn players(file: &Path) -> Vec<Command> {
    let list: [(&str, &[&str]); 4] = [("paplay", &[]), ("pw-play", &[]), ("aplay", &["-q"]), ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"])];
    list.into_iter()
        .map(|(program, args)| {
            let mut c = Command::new(program);
            c.args(args).arg(file);
            c
        })
        .collect()
}

pub fn create(st: &mut AppState, frame_animation: bool) {
    let made = edit(st, "Create timeline", |m, s| {
        if frame_animation {
            return frames::create(m, s, from_seconds(frames::DEFAULT_DELAY)?);
        }
        if m.timeline != Timeline::None {
            return Err("The document already has a timeline.".into());
        }
        m.timeline = Timeline::Video(VideoTimeline::new(FrameRate::default(), 5 * SECOND));
        Ok(())
    });
    if made && let Some(id) = st.active_layer_id() {
        st.panels.timeline.open.insert(id);
    }
}

// ---- Keyframes ----

fn prop_name(p: Prop) -> &'static str {
    match p {
        Prop::Position => "Position",
        Prop::Scale => "Scale",
        Prop::Rotation => "Rotation",
        Prop::Opacity => "Opacity",
        Prop::Visible => "Visibility",
        Prop::MaskPosition => "Mask position",
        Prop::MaskEnabled => "Mask",
        Prop::Style => "Layer style",
        Prop::TextWarp => "Text warp",
        Prop::GlobalLight => "Global light",
    }
}

/// The properties that a layer shows when it is open.
fn props(l: &Layer, clip: Option<&Clip>) -> Vec<Prop> {
    let mut out = vec![Prop::Position, Prop::Scale, Prop::Rotation, Prop::Opacity, Prop::Style];
    if l.has_mask {
        out.extend([Prop::MaskPosition, Prop::MaskEnabled]);
    }
    if l.kind == LayerKind::Text {
        out.push(Prop::TextWarp);
    }
    if let Some(c) = clip {
        out.extend(c.tracks.keys().filter(|p| !out.contains(p)).copied().collect::<Vec<_>>());
    }
    out
}

/// The value of a property at the playhead.
fn value(session: &StudioSession, v: &VideoTimeline, i: usize, prop: Prop) -> PropValue {
    let doc = &session.doc;
    let l = &doc.layers[i];
    if let Some(x) = v.clips.get(&l.id).and_then(|c| c.value_at(prop, v.current)) {
        return x;
    }
    let offset = |k: usize| [doc.layers[k].offset_x as f64, doc.layers[k].offset_y as f64];
    match prop {
        Prop::Position => {
            let (o, g) = (offset(i), Tree::new(doc).group_offset(i, offset));
            PropValue::Pair([o[0] - g[0], o[1] - g[1]])
        }
        Prop::Scale => PropValue::Pair([100.0, 100.0]),
        Prop::Rotation => PropValue::Number(0.0),
        Prop::Opacity => PropValue::Number(opacity_to_percent(l.opacity)),
        Prop::Visible => PropValue::Flag(l.flags.visible),
        Prop::MaskPosition => PropValue::Pair([0.0, 0.0]),
        Prop::MaskEnabled => PropValue::Flag(l.flags.mask_enabled),
        Prop::Style => PropValue::Style(Arc::new(StyleState::capture(session, l))),
        Prop::TextWarp => PropValue::Warp(Warp::default()),
        Prop::GlobalLight => PropValue::Pair([120.0, 30.0]),
    }
}

/// Writes a keyframe at the playhead. A new keyframe gets the easing of the keyframe before it.
fn put_key(v: &mut VideoTimeline, s: &StudioSession, layer: u32, prop: Prop, value: PropValue) -> KeyRef {
    let t = v.current;
    let half = frame_length(v) / 2;
    let clip = v.clip_mut(layer);
    if matches!(prop, Prop::Scale | Prop::Rotation) && clip.anchor.is_none() {
        // The layer turns around the center of its visible pixels, also when the pixels change later.
        clip.anchor = Some(video::content_center(&s.doc, layer));
    }
    let source = clip.source_time(t);
    let track = clip.tracks.entry(prop).or_default();
    let time = track.find_near(source, half).map_or(source, |i| track.keys()[i].time);
    let before = track.keys().iter().rev().find(|k| k.time <= time).map_or(Interp::Linear, |k| k.interp);
    track.insert(Key { time, value, interp: before });
    KeyRef { layer, prop, time }
}

fn layer_index(s: &StudioSession, id: u32) -> Result<usize, String> {
    s.doc.find_layer_index(id).ok_or_else(|| "This layer does not exist any more.".to_string())
}

/// The stopwatch: starts to animate a property, or removes all its keyframes.
pub fn toggle_track(st: &mut AppState, layer: u32, prop: Prop) {
    let label = format!("Animate {}", prop_name(prop).to_lowercase());
    let mut key = None;
    edit(st, &label, |m, s| {
        let now = value(s, m.video()?, layer_index(s, layer)?, prop);
        let v = m.video_mut()?;
        if v.clip_mut(layer).tracks.remove(&prop).is_none() {
            key = Some(put_key(v, s, layer, prop, now));
        }
        Ok(())
    });
    st.panels.timeline.selected.retain(|k| (k.layer, k.prop) != (layer, prop));
    if let Some(k) = key {
        st.panels.timeline.selected = vec![k];
    }
}

/// Adds a keyframe with the current value at the playhead, or removes the keyframe that is there.
pub fn toggle_key(st: &mut AppState, layer: u32, prop: Prop) {
    let mut selected = Vec::new();
    edit(st, "Keyframe", |m, s| {
        let now = value(s, m.video()?, layer_index(s, layer)?, prop);
        let v = m.video_mut()?;
        let (t, half) = (v.current, frame_length(v) / 2);
        let clip = v.clip_mut(layer);
        let source = clip.source_time(t);
        if let Some(track) = clip.tracks.get_mut(&prop)
            && let Some(i) = track.find_near(source, half)
        {
            track.remove(i);
            if track.keys().is_empty() {
                clip.tracks.remove(&prop);
            }
            return Ok(());
        }
        selected.push(put_key(v, s, layer, prop, now));
        Ok(())
    });
    st.panels.timeline.selected = selected;
}

/// Sets one number of a property at the playhead. A property with keyframes gets a keyframe.
fn set_value(st: &mut AppState, layer: u32, prop: Prop, part: usize, to: f32, phase: Edit) {
    let label = prop_name(prop);
    let animated = matches!(&st.session().v5.motion.timeline, Timeline::Video(v) if v.clips.get(&layer).is_some_and(|c| c.tracks.contains_key(&prop)));
    // The document stores these values itself. Without a stopwatch they are the same for the complete time.
    if !animated && st.panels.timeline.base.is_none() && matches!(prop, Prop::Position | Prop::Opacity) {
        let Some(i) = st.session().doc.find_layer_index(layer) else { return };
        let l = &st.session().doc.layers[i];
        let byte = (to * 2.55).round().clamp(0.0, 255.0) as u8;
        let whole = to.round() as i32;
        let now = [l.offset_x, l.offset_y];
        let PropValue::Pair(shown) = value(st.session(), &VideoTimeline::new(FrameRate::default(), SECOND), i, Prop::Position) else { return };
        let target = whole + now[part.min(1)] - shown[part.min(1)].round() as i32;
        let changed = if prop == Prop::Opacity { l.opacity != byte } else { now[part.min(1)] != target };
        st.edit(label, phase, changed, |s| {
            let l = &mut s.doc.layers[i];
            match (prop, part) {
                (Prop::Opacity, _) => l.opacity = byte,
                (_, 0) => l.offset_x = target,
                _ => l.offset_y = target,
            }
        });
        return;
    }
    gesture(st, label, phase, |m, s| {
        let mut now = value(s, m.video()?, layer_index(s, layer)?, prop);
        match &mut now {
            PropValue::Pair(p) => p[part.min(1)] = to as f64,
            PropValue::Number(n) => *n = to as f64,
            PropValue::Warp(w) => {
                w.bend = to as f64;
                if w.kind == WarpKind::None {
                    w.kind = WarpKind::Arc;
                }
            }
            PropValue::Flag(_) | PropValue::Style(_) => return Ok(()),
        }
        if !prop.accepts(&now) {
            return Err(format!("{} cannot have this value.", prop_name(prop)));
        }
        put_key(m.video_mut()?, s, layer, prop, now);
        Ok(())
    });
}

fn set_flag(st: &mut AppState, layer: u32, prop: Prop, on: bool) {
    edit(st, prop_name(prop), |m, s| {
        put_key(m.video_mut()?, s, layer, prop, PropValue::Flag(on));
        Ok(())
    });
}

/// The time of the nearest keyframe before or after the playhead.
fn neighbour(v: &VideoTimeline, layer: u32, prop: Prop, after: bool) -> Option<Ticks> {
    let c = v.clips.get(&layer)?;
    let times = c.tracks.get(&prop)?.keys().iter().map(|k| c.timeline_time(k.time));
    let here = v.rate.frame_at(v.current);
    if after { times.filter(|t| v.rate.nearest_frame(*t) > here).min() } else { times.filter(|t| v.rate.nearest_frame(*t) < here).max() }
}

/// Moves the selected keyframes by a distance in time. The keyframes stay on frames and inside the timeline.
fn move_keys(m: &mut motion::State, keys: &[KeyRef], by: Ticks) -> Result<Vec<KeyRef>, String> {
    let v = m.video_mut()?;
    let end = v.rate.frame_start((v.frame_count() - 1).max(0));
    let times: Vec<Ticks> = keys.iter().filter_map(|k| v.clips.get(&k.layer).map(|c| c.timeline_time(k.time))).collect();
    let (Some(first), Some(last)) = (times.iter().min(), times.iter().max()) else { return Ok(Vec::new()) };
    // A keyframe can already be outside. Then it can only move back.
    let by = by.clamp((-first).min(0), (end - last).max(0));
    let mut taken: Vec<(KeyRef, Key)> = Vec::new();
    for k in keys {
        if let Some(track) = v.clips.contains_key(&k.layer).then(|| v.clip_mut(k.layer).tracks.get_mut(&k.prop)).flatten()
            && let Some(i) = track.keys().iter().position(|x| x.time == k.time)
            && let Some(key) = track.remove(i)
        {
            taken.push((*k, key));
        }
    }
    let mut out = Vec::new();
    for (k, mut key) in taken {
        let t = {
            let c = v.clip(k.layer);
            v.rate.frame_start(v.rate.nearest_frame(c.timeline_time(k.time) + by))
        };
        let clip = v.clip_mut(k.layer);
        key.time = clip.source_time(t);
        out.push(KeyRef { time: key.time, ..k });
        clip.tracks.entry(k.prop).or_default().insert(key);
    }
    Ok(out)
}

/// Removes the selected keyframes, or the active frame of a frame animation.
pub fn delete(st: &mut AppState) -> bool {
    if matches!(st.session().v5.motion.timeline, Timeline::Frames(_)) {
        return delete_frame(st);
    }
    let keys = std::mem::take(&mut st.panels.timeline.selected);
    if keys.is_empty() {
        return false;
    }
    edit(st, if keys.len() == 1 { "Delete keyframe" } else { "Delete keyframes" }, |m, _| {
        let v = m.video_mut()?;
        for k in &keys {
            if !v.clips.contains_key(&k.layer) {
                continue;
            }
            let clip = v.clip_mut(k.layer);
            if let Some(track) = clip.tracks.get_mut(&k.prop) {
                track.retain(|x| x.time != k.time);
                if track.keys().is_empty() {
                    clip.tracks.remove(&k.prop);
                }
            }
        }
        Ok(())
    })
}

/// Sets the movement from the selected keyframes to the next ones.
pub fn set_easing(st: &mut AppState, easing: Interp, phase: Edit) {
    let keys = st.panels.timeline.selected.clone();
    gesture(st, "Easing", phase, |m, _| {
        let v = m.video_mut()?;
        for k in &keys {
            if !v.clips.contains_key(&k.layer) {
                continue;
            }
            if let Some(track) = v.clip_mut(k.layer).tracks.get_mut(&k.prop)
                && let Some(old) = track.keys().iter().find(|x| x.time == k.time).cloned()
            {
                track.insert(Key { interp: easing, ..old });
            }
        }
        Ok(())
    });
}

fn set_easing_once(st: &mut AppState, easing: Interp) {
    for phase in [Edit::Begin, Edit::Change, Edit::End] {
        set_easing(st, easing, phase);
    }
}

/// The easing of the first selected keyframe.
fn easing_of(v: &VideoTimeline, keys: &[KeyRef]) -> Option<Interp> {
    let k = keys.first()?;
    v.clips.get(&k.layer)?.tracks.get(&k.prop)?.keys().iter().find(|x| x.time == k.time).map(|x| x.interp)
}

const EASINGS: [(&str, Interp); 6] = [
    ("Linear", Interp::Linear),
    ("Hold", Interp::Hold),
    ("Ease in", Interp::EaseIn),
    ("Ease out", Interp::EaseOut),
    ("Ease in and out", Interp::EaseInOut),
    ("Custom curve", Interp::Bezier([0.33, 0.0, 0.2, 1.0])),
];

fn easing_name(i: Interp) -> &'static str {
    match i {
        Interp::Linear => "Linear",
        Interp::Hold => "Hold",
        Interp::EaseIn => "Ease in",
        Interp::EaseOut => "Ease out",
        Interp::EaseInOut => "Ease in and out",
        Interp::Bezier(_) => "Custom curve",
        Interp::Spring { .. } => "Spring",
    }
}

/// The handles that give the same curve.
fn handles(i: Interp) -> [f64; 4] {
    match i {
        Interp::Bezier(h) => h,
        Interp::EaseIn => [0.42, 0.0, 1.0, 1.0],
        Interp::EaseOut => [0.0, 0.0, 0.58, 1.0],
        Interp::EaseInOut => [0.42, 0.0, 0.58, 1.0],
        Interp::Linear | Interp::Hold | Interp::Spring { .. } => [0.33, 0.33, 0.67, 0.67],
    }
}

// ---- Clips ----

/// Moves a clip or one of its ends to a new time. `by` is the distance from the start of the drag.
fn drag_clip(m: &mut motion::State, layer: u32, part: Part, by: Ticks) -> Result<(), String> {
    let v = m.video_mut()?;
    let (one, rate, end_of_time) = (frame_length(v), v.rate, v.duration);
    let near = |t: Ticks| rate.frame_start(rate.nearest_frame(t));
    let mut clip = v.clip(layer);
    match part {
        Part::Body => {
            clip.start = near(clip.start + by).clamp(0, (MAX_TIME - clip.duration).max(0));
            video::set_clip(v, layer, clip)?;
        }
        Part::Start => video::trim(v, layer, true, near(clip.start + by).clamp(0, (clip.end() - one).max(0)))?,
        Part::End => video::trim(v, layer, false, near(clip.end() + by).clamp(clip.start + one, MAX_TIME))?,
    }
    let end = v.clip(layer).end();
    if end > end_of_time {
        v.extend_to(end);
    }
    Ok(())
}

// ---- Frame animation ----

pub fn delete_frame(st: &mut AppState) -> bool {
    edit(st, "Delete frame", |m, _| {
        let a = m.frames_mut()?;
        frames::delete(a, a.active)
    })
}

pub fn add_frame(st: &mut AppState, at_end: bool) {
    let mut new = None;
    edit(st, if at_end { "New frame" } else { "Duplicate frame" }, |m, _| {
        let (active, n) = m.frames().map(|a| (a.active, a.frames.len()))?;
        new = Some(frames::add_copy(m, active, if at_end { n } else { active + 1 }, None)?);
        Ok(())
    });
    if let Some(i) = new {
        go_frame(st, i);
    }
}

fn show_active_frame(st: &mut AppState) {
    if let Timeline::Frames(a) = &st.session().v5.motion.timeline {
        let i = a.active;
        go_frame(st, i);
    }
}

pub fn move_frame(st: &mut AppState, from: usize, to: usize) {
    if from == to {
        return;
    }
    edit(st, "Move frame", |m, _| {
        let a = m.frames_mut()?;
        if from >= a.frames.len() || to >= a.frames.len() {
            return Err("This frame does not exist any more.".into());
        }
        frames::move_frame(a, from, to);
        Ok(())
    });
}

fn set_delay(st: &mut AppState, index: usize, seconds: f32, phase: Edit) {
    gesture(st, "Frame duration", phase, |m, _| {
        let delay = from_seconds(seconds as f64)?;
        if let Some(f) = m.frames_mut()?.frames.get_mut(index) {
            Arc::make_mut(f).delay = delay;
        }
        Ok(())
    });
}

fn tween(st: &mut AppState) {
    let count = st.panels.timeline.tween_count.round().clamp(1.0, 100.0) as usize;
    st.controls.open_select = None;
    edit(st, "Tween", |m, _| {
        let index = m.frames()?.active;
        let parts = frames::TweenParts { position: true, opacity: true, effects: true };
        frames::tween(m, index, count, parts, None, Interp::Linear)
    });
}

const LOOPS: [(&str, u32); 5] = [("Forever", 0), ("Once", 1), ("3 times", 3), ("5 times", 5), ("10 times", 10)];

fn set_plays(st: &mut AppState, plays: u32) {
    edit(st, "Loop count", |m, _| {
        match &mut m.timeline {
            Timeline::Frames(a) => a.plays = plays,
            Timeline::Video(v) => v.plays = plays,
            Timeline::None => return Err("The document has no timeline.".into()),
        }
        Ok(())
    });
}

// ---- Sound ----

fn add_sound(st: &mut AppState, path: std::path::PathBuf) {
    let start = match &st.session().v5.motion.timeline {
        Timeline::Video(v) => to_seconds(v.current),
        _ => 0.0,
    };
    if st.apply("timeline.importAudio", &json!({"path": path.display().to_string(), "start": start})).is_some() {
        st.info(format!("{} is on the timeline.", path.file_name().unwrap_or_default().to_string_lossy()));
    }
}

/// Changes one sound with a drag or a number field.
fn change_sound(st: &mut AppState, id: u32, label: &str, phase: Edit, f: impl FnOnce(&mut AudioClip)) {
    gesture(st, label, phase, |m, _| {
        if let Some(c) = m.audio.iter_mut().find(|c| c.id == id) {
            f(c);
        }
        Ok(())
    });
}

fn drag_sound(m: &mut motion::State, id: u32, part: Part, by: Ticks) {
    let length = |m: &motion::State, c: &AudioClip| m.sounds.get(&c.sound).map_or(c.offset + c.duration, |s| s.duration());
    let Some(i) = m.audio.iter().position(|c| c.id == id) else { return };
    let whole = length(m, &m.audio[i]);
    let c = &mut m.audio[i];
    let shortest = SECOND / 20;
    match part {
        Part::Body => c.start = (c.start + by).max(0),
        Part::Start => {
            // The sound has nothing before its start.
            let by = by.clamp(-c.offset.min(c.start), (c.duration - shortest).max(0));
            (c.start, c.offset, c.duration) = (c.start + by, c.offset + by, c.duration - by);
        }
        Part::End => c.duration = (c.duration + by).clamp(shortest, (whole - c.offset).max(shortest)),
    }
}

/// A picture of a sound: the peaks, and the loudness in a stronger tone.
fn wave_picture(m: &motion::State, c: &AudioClip, ink: [u8; 3]) -> Option<Pixels> {
    const H: usize = 40;
    let s = m.sounds.get(&c.sound)?;
    let at = |t: Ticks| (to_seconds(t) * s.rate as f64).max(0.0) as usize;
    let columns = (to_seconds(c.duration) * 60.0).clamp(64.0, 2048.0) as usize;
    let data = waveform(s, at(c.offset), at(c.offset + c.duration), columns);
    let mut px = vec![0u8; columns * H * 4];
    for (x, [lo, hi, rms]) in data.into_iter().enumerate() {
        for y in 0..H {
            let level = 1.0 - (y as f32 + 0.5) / (H as f32 * 0.5);
            let a = if level.abs() <= rms.max(0.012) { 230 } else if level >= lo && level <= hi { 110 } else { continue };
            px[(y * columns + x) * 4..][..4].copy_from_slice(&[ink[0], ink[1], ink[2], a]);
        }
    }
    Some(Pixels::from_rgba(columns as u32, H as u32, px))
}

// ---- The scale of the time area ----

pub fn area(st: &AppState) -> Rect {
    crate::shell::areas(st).timeline
}

#[derive(Clone, Copy, Debug)]
struct Scale {
    /// The time at the left edge.
    start: f64,
    per_px: f64,
    w: f32,
}

impl Scale {
    fn new(st: &AppState, v: &VideoTimeline) -> Scale {
        let s = &st.panels.timeline;
        let w = (area(st).w - LEFT - 1.0).max(80.0);
        let room = (w - 2.0 * PAD_X) as f64;
        let fit = v.duration.max(1) as f64 / room;
        // A frame is not wider than 24 pixels.
        let finest = (frame_length(v) as f64 / 24.0).min(fit);
        let per_px = fit * (finest / fit).powf(s.zoom.clamp(0.0, 1.0) as f64);
        Scale { start: s.scroll.clamp(0.0, (v.duration as f64 - room * per_px).max(0.0)), per_px, w }
    }

    fn x(&self, t: Ticks) -> f32 {
        PAD_X + ((t as f64 - self.start) / self.per_px) as f32
    }

    fn t(&self, x: f32) -> Ticks {
        (self.start + (x - PAD_X) as f64 * self.per_px).round() as Ticks
    }

    fn shows(&self, x: f32) -> bool {
        (-8.0..=self.w + 8.0).contains(&x)
    }
}

/// Changes the scale. The playhead, or the middle of the view, keeps its place.
fn set_zoom(st: &mut AppState, zoom: f32) {
    let Timeline::Video(v) = &st.session().v5.motion.timeline else { return };
    let old = Scale::new(st, v);
    let (current, x) = (v.current, old.x(v.current));
    let (fixed, x) = if (0.0..=old.w).contains(&x) { (current, x) } else { (old.t(old.w * 0.5), old.w * 0.5) };
    let v = v.clone();
    st.panels.timeline.zoom = zoom.clamp(0.0, 1.0);
    let new = Scale::new(st, &v);
    st.panels.timeline.scroll = (fixed as f64 - (x - PAD_X) as f64 * new.per_px).max(0.0);
}

/// Distance in frames between two labels and between two small marks.
fn ticks(rate: FrameRate, per_px: f64) -> (i64, i64) {
    let n = rate.nominal() as i64;
    let px = |frames: i64| rate.frame_start(frames) as f64 / per_px;
    let mut steps: Vec<i64> = [1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 20, 25, 30, 50, 60].into_iter().filter(|s| n % s == 0 && *s < n).collect();
    steps.extend([1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600, 7200, 18_000, 36_000].map(|s| s * n));
    let major = steps.iter().copied().find(|s| px(*s) >= 64.0).unwrap_or(36_000 * n);
    let minor = steps.iter().copied().find(|s| major % s == 0 && px(*s) >= 6.0 && major / s <= 15).unwrap_or(major);
    (major, minor)
}

/// "0:02" for a full second, "12f" for a frame between two seconds.
fn tick_label(rate: FrameRate, frame: i64) -> String {
    let n = rate.nominal() as i64;
    let (s, f) = (frame / n, frame % n);
    if f != 0 {
        format!("{f}f")
    } else if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

// ---- Drags ----

fn grab(st: &mut AppState, what: What, per_px: f64) {
    stop_play(st);
    st.commit_typing();
    st.controls.open_select = None;
    st.panels.timeline.grab = Some(Grab { what, moved: 0.0, live: false, per_px });
}

/// Adds the movement of the pointer to the active drag. A press that moves less than 3 pixels is not a drag.
fn follow_pointer(st: &mut AppState, d: &Drag) -> Option<(Grab, bool)> {
    let g = st.panels.timeline.grab.as_mut()?;
    g.moved = d.dx;
    let begins = !g.live && g.moved.abs() >= 3.0;
    g.live |= begins;
    let out = *g;
    if d.phase == Phase::Up {
        st.panels.timeline.grab = None;
    }
    Some((out, begins))
}

/// A drag that changes the timeline by a distance in time.
fn drag_change(st: &mut AppState, d: &Drag, label: &str, f: impl FnOnce(&mut motion::State, Ticks) -> Result<(), String>) {
    let Some((g, begins)) = follow_pointer(st, d) else { return };
    if begins {
        gesture(st, label, Edit::Begin, |_, _| Ok(()));
    }
    if g.live {
        let by = if d.cancelled() { 0 } else { (g.moved as f64 * g.per_px).round() as Ticks };
        gesture(st, label, if d.phase == Phase::Up { Edit::End } else { Edit::Change }, |m, _| f(m, by));
    }
}

fn part_at(x: f32, from: f32, to: f32) -> Option<Part> {
    // A short bar keeps a middle part that moves it.
    let reach = REACH.min((to - from) / 4.0);
    if x < from - REACH || x > to + REACH {
        None
    } else if x < from + reach {
        Some(Part::Start)
    } else if x > to - reach {
        Some(Part::End)
    } else {
        Some(Part::Body)
    }
}

fn ruler_drag(st: &mut AppState, sc: Scale, d: &Drag) {
    let Timeline::Video(v) = &st.session().v5.motion.timeline else { return };
    if d.phase == Phase::Down {
        let near = |t: Ticks| (d.x - sc.x(t)).abs() <= REACH;
        let what = match (d.y <= 10.0, near(v.work.0), near(v.work.1)) {
            (true, _, true) => What::Work(Part::End),
            (true, true, _) => What::Work(Part::Start),
            _ => What::Playhead,
        };
        grab(st, what, sc.per_px);
        if what == What::Playhead {
            scrub(st, sc.t(d.x));
        }
        return;
    }
    match st.panels.timeline.grab.map(|g| g.what) {
        Some(What::Playhead) => {
            scrub(st, sc.t(d.x));
            if d.phase == Phase::Up {
                st.panels.timeline.grab = None;
                rest(st);
            }
        }
        Some(What::Work(part)) => drag_change(st, d, "Work area", |m, by| {
            let v = m.video_mut()?;
            let one = frame_length(v);
            let near = |t: Ticks| v.rate.frame_start(v.rate.nearest_frame(t));
            if part == Part::Start {
                v.work.0 = near(v.work.0 + by).clamp(0, (v.work.1 - one).max(0));
            } else {
                // The end of the timeline does not need to be on a frame.
                let end = v.work.1 + by;
                v.work.1 = if end >= v.duration { v.duration } else { near(end).max(v.work.0 + one) };
            }
            Ok(())
        }),
        _ => {}
    }
}

fn clip_drag(st: &mut AppState, layer: u32, sc: Scale, d: &Drag) {
    if d.phase == Phase::Down {
        if let Some(i) = st.session().doc.find_layer_index(layer) {
            st.select_layer(i);
        }
        let Timeline::Video(v) = &st.session().v5.motion.timeline else { return };
        let c = v.clip(layer);
        if let Some(part) = part_at(d.x, sc.x(c.start), sc.x(c.end())) {
            grab(st, What::Clip(layer, part), sc.per_px);
        }
        return;
    }
    if let Some(What::Clip(layer, part)) = st.panels.timeline.grab.map(|g| g.what) {
        drag_change(st, d, if part == Part::Body { "Move clip" } else { "Trim clip" }, |m, by| drag_clip(m, layer, part, by));
    }
}

fn sound_drag(st: &mut AppState, id: u32, sc: Scale, d: &Drag) {
    if d.phase == Phase::Down {
        let Some((from, to)) = st.session().v5.motion.audio.iter().find(|c| c.id == id).map(|c| (sc.x(c.start), sc.x(c.start + c.duration))) else { return };
        if let Some(part) = part_at(d.x, from, to) {
            grab(st, What::Sound(id, part), sc.per_px);
        }
        return;
    }
    if let Some(What::Sound(id, part)) = st.panels.timeline.grab.map(|g| g.what) {
        drag_change(st, d, if part == Part::Body { "Move sound" } else { "Trim sound" }, |m, by| {
            drag_sound(m, id, part, by);
            Ok(())
        });
    }
}

/// The keyframes of one row: press selects, drag moves, a drag from an empty place selects all keyframes on its way.
fn track_drag(st: &mut AppState, layer: u32, prop: Prop, sc: Scale, d: &Drag) {
    let keys: Vec<(KeyRef, f32)> = match &st.session().v5.motion.timeline {
        Timeline::Video(v) => v
            .clips
            .get(&layer)
            .and_then(|c| Some((c, c.tracks.get(&prop)?)))
            .map(|(c, t)| t.keys().iter().map(|k| (KeyRef { layer, prop, time: k.time }, sc.x(c.timeline_time(k.time)))).collect())
            .unwrap_or_default(),
        _ => return,
    };
    if d.phase == Phase::Down {
        let hit = keys.iter().filter(|(_, x)| (x - d.x).abs() <= REACH).min_by(|a, b| (a.1 - d.x).abs().total_cmp(&(b.1 - d.x).abs())).map(|k| k.0);
        let s = &mut st.panels.timeline;
        let Some(key) = hit else {
            s.selected.clear();
            s.last_press = None;
            grab(st, What::Range(d.x), sc.per_px);
            return;
        };
        let double = s.last_press.is_some_and(|(k, t)| k == key && t.elapsed() < Duration::from_millis(400));
        s.last_press = (!double).then(|| (key, Instant::now()));
        if !s.selected.contains(&key) {
            s.selected = vec![key];
        }
        s.start_keys = s.selected.clone();
        grab(st, What::Keys(key), sc.per_px);
        if double {
            st.controls.open_select = Some(EASE.into());
        }
        return;
    }
    match st.panels.timeline.grab.map(|g| g.what) {
        Some(What::Keys(pressed)) => {
            let from = st.panels.timeline.start_keys.clone();
            let mut now = None;
            drag_change(st, d, if from.len() == 1 { "Move keyframe" } else { "Move keyframes" }, |m, by| {
                now = Some(move_keys(m, &from, by)?);
                Ok(())
            });
            match now {
                Some(keys) => st.panels.timeline.selected = keys,
                // A press on one of many selected keyframes selects only this one.
                None if d.phase == Phase::Up => st.panels.timeline.selected = vec![pressed],
                None => {}
            }
        }
        Some(What::Range(from)) => {
            let (a, b) = (from.min(d.x), from.max(d.x));
            if b - a >= 3.0 {
                st.panels.timeline.selected = keys.into_iter().filter(|(_, x)| *x >= a && *x <= b).map(|k| k.0).collect();
            }
            if d.phase == Phase::Up {
                st.panels.timeline.grab = None;
            }
        }
        _ => {}
    }
}

fn frame_drag(st: &mut AppState, index: usize, d: &Drag) {
    if d.phase == Phase::Down {
        grab(st, What::Frame(index), 1.0);
        return;
    }
    let count = st.session().v5.motion.frames().map_or(0, |a| a.frames.len());
    let Some((g, _)) = follow_pointer(st, d) else { return };
    if d.phase == Phase::Up && !d.cancelled() {
        if g.live { move_frame(st, index, frame_target(index, g.moved, count)) } else { go_frame(st, index) }
    }
}

/// The place of a frame after a drag by `moved` pixels.
fn frame_target(index: usize, moved: f32, count: usize) -> usize {
    (index as f32 + (moved / FRAME_STEP).round()).clamp(0.0, count.saturating_sub(1) as f32) as usize
}

// ---- View ----

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    let area = area(ui.s);
    let m = synced(ui.s);
    let content = match &m.timeline {
        Timeline::Video(v) => video_view(ui, &m, v, area),
        Timeline::Frames(a) => frames_view(ui, a, area),
        Timeline::None => start_view(ui, area),
    };
    col().key("timeline").w(area.w).h(area.h).fill(ui.t.panel).child(top_bar(ui, &m, area)).child(ui.hr()).child(content)
}

/// A 20-pixel button for the rows.
fn mini(ui: &Ui, key: String, ic: &'static Icon, name: &str, look: Look) -> El {
    let t = ui.t;
    let b = row().key(key).role("button").size(20.0, 20.0).radius(4.0).center().help(name.to_string());
    match look {
        Look::Disabled => b.child(icon(ic, 14.0).color(alpha(t.text3, 0.4))),
        _ => b.hover(t.press).hit().child(icon(ic, 14.0).color(if look == Look::On { t.accent_text } else { t.text2 })),
    }
}

fn typing(ui: &Ui, w: f32) -> El {
    el().w(w).child(TextInput::new(&ui.s.controls.typing_edit.0).placeholder("").on_edit(|st: &mut AppState| &mut st.controls.typing_edit.0).build(ui.kit).key("typing-input").w(w))
}

fn type_time(st: &mut AppState, typed: &str) {
    let Timeline::Video(v) = &st.session().v5.motion.timeline else { return };
    // A number without a colon is a time in seconds.
    let t = if typed.contains([':', ';']) {
        v.rate.parse_timecode(typed, v.drop_frame).map(|n| v.rate.frame_start(n - v.start_frame))
    } else {
        crate::ui::number::parse(typed).ok_or_else(|| format!("\"{typed}\" is not a time. Type a time such as 00:00:02:14 or 2.5.")).and_then(|s| from_seconds(s as f64))
    };
    match t {
        Ok(t) => go(st, t),
        Err(e) => st.error(e),
    }
}

fn top_bar(ui: &Ui, m: &motion::State, area: Rect) -> El {
    let any = m.timeline != Timeline::None;
    let (is_frames, plays) = match &m.timeline {
        Timeline::None => (ui.s.panels.timeline.want_frames, 1),
        Timeline::Frames(a) => (true, a.plays),
        Timeline::Video(v) => (false, v.plays),
    };
    let playing = is_playing(ui.s);
    let button = |key: &str, ic: &'static Icon, name: &str, on: bool, f: fn(&mut AppState)| {
        let b = ui.icon_btn(key, ic, name, if !any { Look::Disabled } else { Look::on(on) });
        if any { b.on_press(f) } else { b }
    };
    let transport = row()
        .key("tl-transport")
        .w(178.0)
        .gap(2.0)
        .items_center()
        .child(button("tl-first", &FIRST, "First frame", false, |st| jump(st, Jump::First)))
        .child(button("tl-back", &icons::STEP_BACK, "Previous frame", false, |st| jump(st, Jump::Back)))
        .child(button("tl-play", if playing { &icons::PAUSE } else { &icons::PLAY }, if playing { "Pause (Shift+Space)" } else { "Play (Shift+Space)" }, playing, toggle_play))
        .child(button("tl-forward", &icons::STEP_FORWARD, "Next frame", false, |st| jump(st, Jump::Forward)))
        .child(button("tl-last", &LAST, "Last frame", false, |st| jump(st, Jump::Last)))
        .child(button("tl-loop", &icons::LOOP, "Repeat forever", any && plays == 0, |st| {
            let forever = match &st.session().v5.motion.timeline {
                Timeline::Frames(a) => a.plays == 0,
                Timeline::Video(v) => v.plays == 0,
                Timeline::None => return,
            };
            set_plays(st, u32::from(forever));
        }));

    let render_w = Ui::btn_w("Render video");
    let right_w = render_w + 8.0 + 28.0;
    let left_w = area.w - 2.0 * size::PAD - right_w - 8.0;
    let mut bar = Bar::new(ui, [area.x + size::PAD, area.y], [left_w, BAR_H]).item(178.0, transport);
    match &m.timeline {
        Timeline::Video(v) => {
            let now = v.timecode(v.current);
            let field = if ui.is_typing("tl-time") {
                typing(ui, 92.0)
            } else {
                let start = now.clone();
                row()
                    .key("tl-time")
                    .role("textbox")
                    .help("Time. Press to type a time")
                    .w(92.0)
                    .h(size::FIELD_H)
                    .radius(size::R_FIELD)
                    .center()
                    .fill(ui.t.control)
                    .hover(ui.t.control_hover)
                    .cursor(Cursor::Text)
                    .hit()
                    .on_press(move |st: &mut AppState| st.begin_typing("tl-time", &start, type_time))
                    .child(text(now).font(TY).color(ui.t.text))
            };
            let fps = Num::new(v.rate.fps() as f32, 1.0, 120.0, "").step(1.0, 2);
            let length = Num::new(to_seconds(v.duration) as f32, 0.04, 36_000.0, "s").step(0.5, 2).curve(3.0);
            bar = bar
                .item(92.0, field)
                .num("tl-fps", "Fps", fps, "119.88", |st, x, phase| {
                    gesture(st, "Frame rate", phase, |m, _| {
                        let rate = FrameRate::from_f64(x as f64)?;
                        let v = m.video_mut()?;
                        (v.rate, v.drop_frame) = (rate, rate.supports_drop_frame());
                        v.current = snap(v, v.current);
                        Ok(())
                    });
                })
                .num("tl-length", "Length", length, "999.99 s", |st, x, phase| {
                    gesture(st, "Timeline length", phase, |m, _| {
                        let v = m.video_mut()?;
                        let new = from_seconds(x as f64)?.max(frame_length(v));
                        let whole = v.work.1 == v.duration;
                        // A layer that shows for the complete time follows the new length.
                        let old = v.duration;
                        let full: Vec<u32> = v.clips.iter().filter(|(_, c)| c.start == 0 && c.duration == old).map(|(id, _)| *id).collect();
                        full.into_iter().for_each(|id| v.clip_mut(id).duration = new);
                        v.duration = new;
                        v.work.1 = if whole { new } else { v.work.1.min(new) };
                        v.work.0 = v.work.0.min((v.work.1 - frame_length(v)).max(0));
                        v.current = snap(v, v.current);
                        Ok(())
                    });
                });
        }
        Timeline::Frames(a) => {
            let n = a.frames.len() as f32;
            bar = bar
                .num("tl-frame", "Frame", Num::new(a.active as f32 + 1.0, 1.0, n.max(1.0), ""), "99999", |st, x, phase| {
                    if phase != Edit::Begin {
                        go_frame(st, (x.round() as usize).saturating_sub(1));
                    }
                })
                .note(&format!("of {}, {:.2} s", a.frames.len(), to_seconds(a.duration())));
        }
        Timeline::None => {}
    }
    bar = bar.item(
        164.0,
        ui.segmented("tl-mode", &["Keyframes", "Frames"], usize::from(is_frames), 164.0, move |st, i| {
            if (i == 1) == is_frames {
                return;
            }
            if any {
                st.panels.timeline.selected.clear();
                st.apply("timeline.convert", &json!({}));
            } else {
                st.panels.timeline.want_frames = i == 1;
            }
        }),
    );
    if matches!(m.timeline, Timeline::Video(_)) {
        let add = ui.icon_btn("tl-add-sound", &icons::AUDIO, "Add a sound (WAV)", Look::Idle).on_press(|st: &mut AppState, tx: &mut Tx| {
            st.pick_file(add_sound);
            st.flush(tx);
        });
        bar = bar.item(28.0, add).item(100.0, zoom_slider(ui, 100.0));
    }
    let render = ui.btn_look("tl-render", "Render video", Button::Secondary, Look::enabled(any));
    let render = if any { render.on_press(crate::dialogs::video::open) } else { render };
    let close = ui.icon_btn("tl-close", &icons::CLOSE, "Close the timeline", Look::Idle).on_press(|st: &mut AppState| st.timeline_open = false);
    row()
        .w(area.w)
        .h(BAR_H)
        .px(size::PAD)
        .items_center()
        .justify_between()
        .child(bar.finish())
        .child(row().w(right_w).gap(8.0).items_center().child(render).child(close))
}

fn zoom_slider(ui: &Ui, w: f32) -> El {
    const KNOB: f32 = 10.0;
    let t = ui.t;
    let zoom = ui.s.panels.timeline.zoom;
    let x = (w - KNOB) * zoom;
    el().key("tl-zoom")
        .role("slider")
        .help("Scale of the time ruler")
        .w(w)
        .h(24.0)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| set_zoom(st, (d.x - KNOB * 0.5) / (w - KNOB)))
        .on_wheel(move |st: &mut AppState, ev: WheelEvent, _| {
            set_zoom(st, zoom + zoom_step(&ev));
            true
        })
        .child(el().absolute(0.0, 10.5).size(w, 3.0).radius(1.5).fill(t.track))
        .child(el().absolute(0.0, 10.5).size(x + KNOB * 0.5, 3.0).radius(1.5).fill(t.text2))
        .child(el().absolute(x, 7.0).size(KNOB, KNOB).radius(KNOB * 0.5).fill(t.knob).border(1.0, rgba(0, 0, 0, 0.28)))
}

fn start_view(ui: &Ui, area: Rect) -> El {
    let want_frames = ui.s.panels.timeline.want_frames;
    let (title, help, label) = if want_frames {
        ("No frame animation", "Each frame stores the position, the visibility, the opacity and the style of all layers.", "Create frames")
    } else {
        ("No timeline", "Keyframes move, scale, turn and fade layers over time. You can export the result as a video or an animated picture.", "Create keyframe timeline")
    };
    col()
        .w(area.w)
        .h(area.h - BAR_H - 1.0)
        .gap(6.0)
        .center()
        .child(ui.text(title, TY_MED, ui.t.text))
        .child(ui.paragraph(help, 360.0))
        .child(ui.gap(6.0))
        .child(ui.btn("tl-create", label, Button::Primary).on_press(move |st: &mut AppState| create(st, want_frames)))
}

fn help_button(ui: &Ui, area: Rect) -> El {
    if ui.is_open(HELP) {
        let w = 300.0;
        let card = ui.paragraph(LIMIT_TEXT, w - 24.0);
        let lines = (measure::small(LIMIT_TEXT) / (w - 40.0)).ceil();
        let h = lines * 15.0 + 26.0;
        ui.popover("tl-help-card", [area.x + LEFT - 40.0, area.y - h - 4.0], [w, h], el().padding(7.0).child(card), |st| st.controls.open_select = None);
    }
    mini(ui, HELP.into(), &icons::INFO, "How to look at the animation", Look::on(ui.is_open(HELP)))
        .on_press(|st: &mut AppState| st.controls.open_select = (st.controls.open_select.as_deref() != Some(HELP)).then(|| HELP.to_string()))
}

// ---- Keyframes ----

fn video_view(ui: &Ui, m: &motion::State, v: &VideoTimeline, area: Rect) -> El {
    let t = ui.t;
    let sc = Scale::new(ui.s, v);
    let rows_h = area.h - BAR_H - 1.0 - RULER_H - 1.0 - SCROLL_H;
    let s = ui.s.session();
    let mut rows = col().w(area.w);
    for (i, l) in s.doc.layers.iter().enumerate().rev() {
        rows = rows.child(layer_row(ui, v, i, l, sc, area.w));
        if ui.s.panels.timeline.open.contains(&l.id) {
            for p in props(l, v.clips.get(&l.id).map(|c| &**c)) {
                rows = rows.child(prop_row(ui, v, i, p, sc, area.w));
            }
        }
    }
    for c in &m.audio {
        rows = rows.child(sound_row(ui, m, c, sc, area.w));
    }
    let x = sc.x(v.current);
    let mut body = el().w(area.w).h(rows_h).child(col().key("tl-rows").w(area.w).h(rows_h).scroll(scroll()).child(rows));
    if (0.0..=sc.w).contains(&x) {
        body = body.child(el().absolute(LEFT + 1.0 + x.round() - 0.5, 0.0).size(1.0, rows_h).fill(t.accent).inert());
    }
    let head = row().w(area.w).h(RULER_H).child(ruler_left(ui, v, area)).child(el().w(1.0).h(RULER_H).fill(t.line)).child(ruler(ui, v, sc));
    col().w(area.w).child(head).child(ui.hr()).child(body).child(time_scroll(ui, v, sc, area.w))
}

/// The left end of the ruler: the actions for the selected keyframes.
fn ruler_left(ui: &Ui, v: &VideoTimeline, area: Rect) -> El {
    let t = ui.t;
    let keys = &ui.s.panels.timeline.selected;
    let out = row().w(LEFT).h(RULER_H).px(size::PAD).gap(6.0).items_center().justify_between();
    let Some(easing) = easing_of(v, keys) else {
        return out.child(ui.hint("Layers")).child(help_button(ui, area));
    };
    if ui.is_open(EASE) {
        easing_popover(ui, easing, area);
    }
    let count = if keys.len() == 1 { "1 keyframe".to_string() } else { format!("{} keyframes", keys.len()) };
    let field = ui.select_field(EASE, easing_name(easing), 132.0).help("Movement to the next keyframe");
    out.child(ui.text(count, TY_SMALL, t.text2)).child(
        row().gap(4.0).items_center().child(field).child(mini(ui, "tl-delete-key".into(), &icons::TRASH, "Delete keyframe", Look::Idle).on_press(|st: &mut AppState| {
            delete(st);
        })),
    )
}

const CURVE: [f32; 2] = [172.0, 176.0];
/// Place and size of the unit square in the curve editor.
const UNIT: [f32; 4] = [22.0, 38.0, 128.0, 100.0];

fn easing_popover(ui: &Ui, easing: Interp, area: Rect) {
    let mut list = col().w(150.0);
    for (i, (name, value)) in EASINGS.into_iter().enumerate() {
        let on = easing_name(easing) == name;
        list = list.child(ui.check_row(format!("tl-ease-{i}"), name, on, 150.0).on_press(move |st: &mut AppState| {
            if !on {
                set_easing_once(st, value);
            }
        }));
    }
    let content = row().gap(10.0).child(list).child(curve_editor(ui, easing));
    let dim = [150.0 + 10.0 + CURVE[0] + 12.0, CURVE[1] + 12.0];
    ui.popover("tl-ease-card", [area.x + size::PAD, area.y - dim[1] - 4.0], dim, content, |st| st.controls.open_select = None);
}

/// The movement as a curve: time to the right, value upwards. A person drags the two handles.
fn curve_editor(ui: &Ui, easing: Interp) -> El {
    let t = ui.t;
    let [ux, uy, uw, uh] = UNIT;
    let at = |x: f64, y: f64| [ux + x as f32 * uw, uy + (1.0 - y as f32) * uh];
    let grid = Shape::new()
        .line([ux, uy], [ux + uw, uy], 1.0, LineCap::Butt, t.line_strong)
        .line([ux, uy + uh], [ux + uw, uy + uh], 1.0, LineCap::Butt, t.line_strong)
        .line([ux, uy], [ux, uy + uh], 1.0, LineCap::Butt, t.line)
        .line([ux + uw, uy], [ux + uw, uy + uh], 1.0, LineCap::Butt, t.line);
    let points = if easing == Interp::Hold { vec![at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0)] } else { (0..=40).map(|k| k as f64 / 40.0).map(|u| at(u, easing.progress(u, 1.0))).collect() };
    let h = handles(easing);
    let (a, b) = (at(h[0], h[1]), at(h[2], h[3]));
    let free = !matches!(easing, Interp::Hold | Interp::Spring { .. });
    let mut shape = grid;
    if free {
        shape = shape.line(at(0.0, 0.0), a, 1.0, LineCap::Round, t.text3).line(at(1.0, 1.0), b, 1.0, LineCap::Round, t.text3);
    }
    shape = shape.stroke_with(points, false, 2.0, LineCap::Round, t.accent);
    let mut out = el()
        .key("tl-curve")
        .role("slider")
        .size(CURVE[0], CURVE[1])
        .radius(size::R_BUTTON)
        .fill(t.control)
        .hit()
        .shape(shape)
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            if d.phase == Phase::Down {
                let far = |p: [f32; 2]| crate::geometry::distance(p, [d.x, d.y]);
                let open = st.controls.open_select.take();
                grab(st, What::Curve(usize::from(far(b) < far(a))), 1.0);
                st.controls.open_select = open;
                set_easing(st, easing, Edit::Begin);
            }
            let Some(What::Curve(i)) = st.panels.timeline.grab.map(|g| g.what) else { return };
            let mut now = handles(easing);
            now[i * 2] = (((d.x - ux) / uw) as f64).clamp(0.0, 1.0);
            now[i * 2 + 1] = ((1.0 - (d.y - uy) / uh) as f64).clamp(-0.35, 1.35);
            // A press does not change a curve. Only a movement does.
            let value = if d.phase == Phase::Down { easing } else { Interp::Bezier(now.map(|x| (x * 1000.0).round() / 1000.0)) };
            if d.phase == Phase::Up {
                let moved = st.panels.timeline.grab.take().is_some_and(|g| g.live);
                set_easing(st, if moved { value } else { easing }, Edit::End);
            } else {
                if d.phase == Phase::Move
                    && let Some(g) = st.panels.timeline.grab.as_mut()
                {
                    g.live = true;
                }
                set_easing(st, value, Edit::Change);
            }
        });
    if free {
        for (i, p) in [a, b].into_iter().enumerate() {
            out = out.child(el().key(format!("tl-handle-{i}")).absolute(p[0] - 5.0, p[1] - 5.0).size(10.0, 10.0).radius(5.0).fill(t.knob).border(1.0, rgba(0, 0, 0, 0.35)));
        }
    }
    out
}

fn ruler(ui: &Ui, v: &VideoTimeline, sc: Scale) -> El {
    let t = ui.t;
    let (major, minor) = ticks(v.rate, sc.per_px);
    let (first, last) = (v.rate.frame_at(sc.t(0.0)).max(0), v.rate.frame_at(sc.t(sc.w).clamp(0, v.duration)));
    let mut shape = Shape::new().rect([0.0, 0.0, sc.w, 8.0], t.control);
    let (a, b) = (sc.x(v.work.0), sc.x(v.work.1));
    let (left, right) = (a.max(0.0), b.min(sc.w));
    if right > left {
        shape = shape.rect([left, 0.0, right - left, 8.0], alpha(t.text3, 0.38));
    }
    for x in [a, b] {
        if (0.0..=sc.w).contains(&x) {
            shape = shape.rect([(x - 2.5).max(0.0), 0.0, 5.0, 8.0], t.text2);
        }
    }
    // Frames that are ready show a green line.
    {
        let p = ui.s.panels.timeline.pictures.borrow();
        if p.revision == ui.s.revision && p.moments.len() > 1 {
            let mut ready: Vec<i64> = p.moments.keys().map(|k| v.rate.frame_at(*k)).collect();
            ready.sort_unstable();
            for part in ready.chunk_by(|x, y| y - x <= 1) {
                let (from, to) = (sc.x(v.rate.frame_start(part[0])).max(0.0), sc.x(v.rate.frame_start(part[part.len() - 1] + 1)).min(sc.w));
                if to > from {
                    shape = shape.rect([from, 8.0, to - from, 2.0], t.ok);
                }
            }
        }
    }
    let mut out = el().key("tl-ruler").role("slider").help("Drag to move the playhead").w(sc.w).h(RULER_H).clip_rounded(0.0).hit();
    let mut n = first - first.rem_euclid(minor);
    while n <= last {
        let x = sc.x(v.rate.frame_start(n));
        let is_major = n.rem_euclid(major) == 0;
        shape = shape.line([x, if is_major { 14.0 } else { 23.0 }], [x, RULER_H], 1.0, LineCap::Butt, if is_major { t.text3 } else { t.line_strong });
        if is_major && x + 40.0 < sc.w {
            out = out.child(el().absolute(x + 4.0, 11.0).child(text(tick_label(v.rate, n)).font(TY_SMALL).color(t.text3)));
        }
        n += minor;
    }
    let x = sc.x(v.current).round();
    out = out.shape(shape);
    if sc.shows(x) {
        let head = Shape::new().rect([0.0, 0.0, 11.0, 9.0], t.accent).line([3.0, 10.0], [8.0, 10.0], 3.0, LineCap::Butt, t.accent).line([5.0, 9.0], [5.0, 20.0], 1.0, LineCap::Butt, t.accent);
        out = out.child(el().key("tl-playhead").absolute(x - 5.5, RULER_H - 19.0).size(11.0, 19.0).shape(head).inert());
    }
    let zoom = ui.s.panels.timeline.zoom;
    out.on_drag(move |st: &mut AppState, d: &mut Drag, _| ruler_drag(st, sc, d)).on_wheel(move |st: &mut AppState, ev: WheelEvent, _| {
        set_zoom(st, zoom + zoom_step(&ev));
        true
    })
}

/// The change of the scale for one event. A touchpad sends many small movements, and a wheel sends few large steps.
fn zoom_step(ev: &WheelEvent) -> f32 {
    if ev.precise || ev.dy == 0.0 { ev.dy * 0.002 } else { ev.dy.signum() * 0.05 }
}

fn time_scroll(ui: &Ui, v: &VideoTimeline, sc: Scale, w: f32) -> El {
    let out = row().w(w).h(SCROLL_H).child(el().w(LEFT + 1.0).h(SCROLL_H));
    let seen = (sc.w - 2.0 * PAD_X) as f64 * sc.per_px;
    if seen >= v.duration as f64 * 0.999 {
        return out;
    }
    let k = sc.w as f64 / v.duration as f64;
    let thumb = ((seen * k) as f32).max(28.0);
    // The thumb can be larger than its share. Then its travel is shorter.
    let travel = (sc.w - thumb).max(1.0) as f64;
    let hidden = v.duration as f64 - seen;
    let x = (sc.start / hidden * travel) as f32;
    out.child(
        el().w(sc.w).h(SCROLL_H).child(
            el().key("tl-scroll")
                .role("scrollbar")
                .absolute(x, 0.0)
                .size(thumb, SCROLL_H)
                .hit()
                .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                    if d.phase == Phase::Down {
                        grab(st, What::Scroll(sc.start), hidden / travel);
                        return;
                    }
                    if let Some((Grab { what: What::Scroll(from), moved, per_px, .. }, _)) = follow_pointer(st, d) {
                        st.panels.timeline.scroll = (from + moved as f64 * per_px).clamp(0.0, hidden);
                    }
                })
                .child(el().absolute(0.0, 3.0).size(thumb, 4.0).radius(2.0).fill(ui.t.track)),
        ),
    )
}

fn row_line(ui: &Ui, w: f32) -> El {
    row().w(w).h(ROW).border_sides([0.0, 0.0, 1.0, 0.0], ui.t.line)
}

/// A keyframe sign: a square for "hold", a diamond for all others. A light border separates it from the bar.
fn key_shape(ui: &Ui, on: bool, hold: bool) -> Shape {
    let t = ui.t;
    let c = if on { t.accent } else { t.text2 };
    if hold {
        return Shape::new().rect([1.5, 1.5, 9.0, 9.0], t.panel).rect([2.5, 2.5, 7.0, 7.0], c);
    }
    // A short and wide line at 45 degrees is a filled diamond.
    let diamond = |s: Shape, half: f32, c| {
        let d = half * 0.5;
        s.line([6.0 - d, 6.0 - d], [6.0 + d, 6.0 + d], half * std::f32::consts::SQRT_2, LineCap::Butt, c)
    };
    diamond(diamond(Shape::new(), 6.0, t.panel), 4.8, c)
}

fn bar(ui: &Ui, from: f32, to: f32, w: f32, on: bool) -> El {
    let t = ui.t;
    let (a, b) = (from.max(-6.0), to.min(w + 6.0));
    let grip = |x: f32| el().absolute(x, 5.0).size(2.0, 8.0).radius(1.0).fill(alpha(t.text3, 0.8));
    let width = (b - a).max(2.0);
    let out = el().absolute(a, 3.0).size(width, 17.0).radius(4.0).fill(if on { t.selection } else { t.control_hover }).border(1.0, if on { t.accent } else { t.line_strong });
    if width > 20.0 { out.child(grip(3.0)).child(grip(width - 5.0)) } else { out }
}

fn layer_row(ui: &Ui, v: &VideoTimeline, i: usize, l: &Layer, sc: Scale, w: f32) -> El {
    let t = ui.t;
    let id = l.id;
    let s = &ui.s.panels.timeline;
    let is_open = s.open.contains(&id);
    let active = ui.s.session().active_layer_idx() == i;
    let indent = layers::depth(&ui.s.session().doc, l).min(6) as f32 * 12.0;
    let arrow = mini(ui, format!("tl-open-{id}"), if is_open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, if is_open { "Hide properties" } else { "Show properties" }, Look::Idle)
        .on_press(move |st: &mut AppState| {
            let open = &mut st.panels.timeline.open;
            if !open.remove(&id) {
                open.insert(id);
            }
        });
    let name = measure::fit(&layers::name(l), LEFT - 70.0 - indent, 12.0, 450.0);
    let left = row()
        .key(format!("tl-layer-{id}"))
        .role("row")
        .w(LEFT)
        .h(ROW - 1.0)
        .gap(6.0)
        .items_center()
        .fill(if active { t.selection } else { alpha(t.panel, 0.0) })
        .hover(if active { t.selection } else { t.hover })
        .hit()
        .on_press(move |st: &mut AppState| st.select_layer(i))
        .child(el().w(6.0 + indent).h(1.0))
        .child(arrow)
        .child(ui.icon(layers::kind_icon(l), 14.0, if l.flags.visible { t.text2 } else { t.text3 }))
        .child(text(name).font(TY).color(if l.flags.visible { t.text } else { t.text3 }));
    let clip = v.clips.get(&id);
    let (from, to) = clip.map_or((0, v.duration), |c| (c.start, c.end()));
    let mut area = el().key(format!("tl-clip-{id}")).role("slider").w(sc.w).h(ROW - 1.0).clip_rounded(0.0).hit().child(bar(ui, sc.x(from), sc.x(to), sc.w, active));
    if let Some(c) = clip
        && !is_open
    {
        // A closed layer shows the times of all its keyframes.
        let mut times: Vec<Ticks> = c.tracks.values().flat_map(|t| t.keys()).map(|k| c.timeline_time(k.time)).collect();
        times.sort_unstable();
        times.dedup();
        let mut shape = Shape::new();
        let mut last = f32::MIN;
        for x in times.into_iter().map(|t| sc.x(t)).filter(|x| sc.shows(*x)) {
            if x - last >= 3.0 {
                shape = shape.line([x - 1.4, 10.1], [x + 1.4, 12.9], 4.0, LineCap::Butt, t.text2);
                last = x;
            }
        }
        area = area.child(el().absolute(0.0, 0.0).size(sc.w, ROW - 1.0).shape(shape).inert());
    }
    let area = area.on_drag(move |st: &mut AppState, d: &mut Drag, _| clip_drag(st, id, sc, d));
    row_line(ui, w).child(left).child(el().w(1.0).h(ROW).fill(t.line)).child(area)
}

fn prop_row(ui: &Ui, v: &VideoTimeline, i: usize, prop: Prop, sc: Scale, w: f32) -> El {
    let t = ui.t;
    let l = &ui.s.session().doc.layers[i];
    let id = l.id;
    let tag = format!("{id}-{}", prop.name());
    let clip = v.clips.get(&id);
    let track = clip.and_then(|c| c.tracks.get(&prop)).filter(|t| !t.keys().is_empty());
    let on = track.is_some();
    let here = clip.zip(track).is_some_and(|(c, k)| k.find_near(c.source_time(v.current), frame_length(v) / 2).is_some());
    let indent = layers::depth(&ui.s.session().doc, l).min(6) as f32 * 12.0;

    let now = value(ui.s.session(), v, i, prop);
    let field = |part: usize, x: f64, w: f32, n: fn(f32) -> Num| {
        ui.num_field(&format!("tl-value-{tag}-{part}"), "", n(x as f32), w, move |st, x, phase| set_value(st, id, prop, part, x, phase))
    };
    let mut values = row().gap(4.0).items_center();
    match &now {
        PropValue::Pair(p) => {
            let n: fn(f32) -> Num = if prop == Prop::Scale { |x| Num::new(x, -1000.0, 1000.0, "%") } else { |x| Num::new(x, -30_000.0, 30_000.0, "") };
            values = values.child(field(0, p[0], 50.0, n)).child(field(1, p[1], 50.0, n));
        }
        PropValue::Number(x) if prop == Prop::Opacity => values = values.child(field(0, *x, 50.0, Num::percent)),
        PropValue::Number(x) => values = values.child(field(0, *x, 56.0, |x| Num::new(x, -3600.0, 3600.0, "°").step(1.0, 1))),
        PropValue::Flag(f) => {
            let f = *f;
            values = values.child(row().key(format!("tl-value-{tag}-0")).role("switch").hit().on_press(move |st: &mut AppState| set_flag(st, id, prop, !f)).child(ui.switch(f)));
        }
        PropValue::Warp(x) => values = values.child(ui.hint(x.kind.name())).child(field(0, x.bend, 56.0, |x| Num::new(x, -100.0, 100.0, "%"))),
        PropValue::Style(_) => {}
    }
    let nav = |key: &str, ic: &'static Icon, name: &str, to: Option<Ticks>| {
        let b = mini(ui, format!("tl-{key}-{tag}"), ic, name, Look::enabled(to.is_some())).w(16.0);
        match to {
            Some(to) => b.on_press(move |st: &mut AppState| go(st, to)),
            None => b,
        }
    };
    let left = row()
        .w(LEFT)
        .h(ROW - 1.0)
        .gap(4.0)
        .items_center()
        .child(el().w(22.0 + indent.min(24.0)).h(1.0))
        .child(
            mini(ui, format!("tl-watch-{tag}"), &STOPWATCH, if on { "Remove all keyframes" } else { "Animate this property" }, Look::on(on))
                .on_press(move |st: &mut AppState| toggle_track(st, id, prop)),
        )
        .child(ui.text(prop_name(prop), TY, if on { t.text } else { t.text2 }).w(78.0))
        .child(values)
        .child(ui.spacer())
        .child(nav("prev", &icons::CHEVRON_LEFT, "Previous keyframe", neighbour(v, id, prop, false)))
        .child(
            mini(ui, format!("tl-add-{tag}"), &icons::KEYFRAME, if here { "Remove keyframe" } else { "Add keyframe" }, Look::on(here))
                .on_press(move |st: &mut AppState| toggle_key(st, id, prop)),
        )
        .child(nav("next", &icons::CHEVRON_RIGHT, "Next keyframe", neighbour(v, id, prop, true)))
        .child(el().w(4.0).h(1.0));

    let mut area = el().key(format!("tl-track-{tag}")).role("listbox").w(sc.w).h(ROW - 1.0).clip_rounded(0.0).hit();
    if let (Some(c), Some(track)) = (clip, track) {
        let selected = &ui.s.panels.timeline.selected;
        let x_of = |k: &Key| sc.x(c.timeline_time(k.time));
        // The line between two keyframes shows that the value changes there.
        let mut shape = Shape::new();
        for k in track.keys().windows(2) {
            let (a, b) = (x_of(&k[0]).max(0.0), x_of(&k[1]).min(sc.w));
            if b > a && k[0].interp != Interp::Hold && k[0].value != k[1].value {
                shape = shape.line([a, 11.5], [b, 11.5], 1.0, LineCap::Butt, alpha(t.text3, 0.7));
            }
        }
        area = area.child(el().absolute(0.0, 0.0).size(sc.w, ROW - 1.0).shape(shape).inert());
        let mut last = f32::MIN;
        for (n, k) in track.keys().iter().enumerate() {
            let x = x_of(k);
            let is_selected = selected.contains(&KeyRef { layer: id, prop, time: k.time });
            // Signs that lie on each other cost time and show nothing.
            if !sc.shows(x) || (x - last < 1.5 && !is_selected) {
                continue;
            }
            last = x;
            area = area.child(
                el().key(format!("tl-key-{tag}-{n}"))
                    .role("option")
                    .absolute(x - 6.0, 5.5)
                    .size(12.0, 12.0)
                    .shape(key_shape(ui, is_selected, k.interp == Interp::Hold)),
            );
        }
    }
    let area = area.on_drag(move |st: &mut AppState, d: &mut Drag, _| track_drag(st, id, prop, sc, d));
    row_line(ui, w).child(left).child(el().w(1.0).h(ROW).fill(t.line)).child(area)
}

fn sound_row(ui: &Ui, m: &motion::State, c: &AudioClip, sc: Scale, w: f32) -> El {
    let t = ui.t;
    let (id, mute) = (c.id, c.mute);
    let gain = Num::new(c.gain_db as f32, -60.0, 24.0, "dB").step(1.0, 1);
    let left = row()
        .w(LEFT)
        .h(ROW - 1.0)
        .gap(6.0)
        .items_center()
        .child(el().w(28.0).h(1.0))
        .child(ui.icon(&icons::AUDIO, 14.0, if mute { t.text3 } else { t.text2 }))
        .child(ui.text(measure::fit(&c.name, 86.0, 12.0, 450.0), TY, if mute { t.text3 } else { t.text }))
        .child(ui.spacer())
        .child(ui.num_field(&format!("tl-gain-{id}"), "", gain, 66.0, move |st, x, phase| change_sound(st, id, "Volume", phase, |c| c.gain_db = x as f64)))
        .child(mini(ui, format!("tl-mute-{id}"), if mute { &icons::EYE_OFF } else { &icons::AUDIO }, if mute { "Sound on" } else { "Mute" }, Look::on(mute)).on_press(move |st: &mut AppState| {
            edit(st, if mute { "Sound on" } else { "Mute sound" }, |m, _| {
                m.audio.iter_mut().filter(|c| c.id == id).for_each(|c| c.mute = !mute);
                Ok(())
            });
        }))
        .child(mini(ui, format!("tl-delete-sound-{id}"), &icons::TRASH, "Remove sound", Look::Idle).on_press(move |st: &mut AppState| {
            st.apply("timeline.deleteAudioClip", &json!({"id": id}));
        }))
        .child(el().w(2.0).h(1.0));
    let (from, to) = (sc.x(c.start), sc.x(c.start + c.duration));
    let mut area = el().key(format!("tl-sound-{id}")).role("slider").w(sc.w).h(ROW - 1.0).clip_rounded(0.0).hit().child(bar(ui, from, to, sc.w, false));
    let picture = {
        let key = (c.sound, c.offset, c.duration, t.dark);
        let mut waves = ui.s.panels.timeline.waves.borrow_mut();
        if waves.len() > 64 {
            waves.clear();
        }
        waves.entry(key).or_insert_with(|| wave_picture(m, c, if t.dark { [210, 210, 210] } else { [50, 50, 50] })).clone()
    };
    if let Some(px) = picture {
        let e = el().absolute(from, 4.0).size((to - from).max(1.0), 15.0).pixels_fit(&px, SurfaceFit::Fill);
        area = area.child(if mute { e.child(el().w_full().h_full().fill(alpha(t.control_hover, 0.6))).inert() } else { e.inert() });
    }
    let area = area.on_drag(move |st: &mut AppState, d: &mut Drag, _| sound_drag(st, id, sc, d));
    row_line(ui, w).child(left).child(el().w(1.0).h(ROW).fill(t.line)).child(area)
}

// ---- Frames ----

/// The pictures of the frames that are visible now. A picture stays until the frame or the document changes.
fn thumbs(st: &AppState, a: &FrameAnimation, from: usize, to: usize, dim: (u32, u32)) -> HashMap<u32, Pixels> {
    let mut p = st.panels.timeline.pictures.borrow_mut();
    if p.revision != st.revision && !st.gesture_active() {
        p.clear();
        p.revision = st.revision;
    }
    let list = &a.frames[from.min(a.frames.len())..to.min(a.frames.len())];
    let same = |old: &Arc<AnimFrame>, f: &Arc<AnimFrame>| old.layers == f.layers && old.opacity == f.opacity;
    let todo: Vec<usize> = (from..from + list.len()).filter(|i| !p.thumbs.get(&a.frames[*i].id).is_some_and(|(old, _)| same(old, &a.frames[*i]))).collect();
    if !todo.is_empty() && !st.gesture_active() {
        let at: Vec<At> = todo.iter().map(|i| At::Index(*i)).collect();
        // An error leaves the frame without a picture.
        let _ = render_frames(st.session(), &at, Some(dim), |k, s| {
            let f = &a.frames[todo[k]];
            p.thumbs.insert(f.id, (f.clone(), surface_pixels(&s)));
            Ok(())
        });
        if p.thumbs.len() > 600 {
            let keep: HashSet<u32> = list.iter().map(|f| f.id).collect();
            p.thumbs.retain(|id, _| keep.contains(id));
        }
    }
    list.iter().filter_map(|f| Some((f.id, p.thumbs.get(&f.id)?.1.clone()))).collect()
}

fn frames_view(ui: &Ui, a: &FrameAnimation, area: Rect) -> El {
    let t = ui.t;
    let n = a.frames.len();
    let top = area.y + BAR_H + 1.0;
    let tools = Bar::new(ui, [area.x + size::PAD, top], [area.w - 2.0 * size::PAD, 32.0]);
    let action = |key: &str, ic: &'static Icon, name: &str, f: fn(&mut AppState)| {
        (((measure::ty(name) + 40.0).ceil()), ui.action_btn(key, ic, name).on_press(f))
    };
    let mut tools_bar = tools;
    for (w, e) in [
        action("tl-new-frame", &icons::PLUS, "New frame", |st| add_frame(st, true)),
        action("tl-duplicate-frame", &icons::COPY, "Duplicate", |st| add_frame(st, false)),
        action("tl-tween-open", &icons::KEYFRAME, "Tween", |st| st.controls.open_select = Some(TWEEN.into())),
        action("tl-reverse", &icons::SWAP, "Reverse", |st| {
            st.apply("timeline.reverse", &json!({}));
        }),
    ] {
        tools_bar = tools_bar.item(w, e);
    }
    let from_layers = "One frame for each layer";
    tools_bar = tools_bar
        .item((measure::ty(from_layers) + 40.0).ceil(), ui.action_btn("tl-from-layers", &icons::LAYERS, from_layers).on_press(|st: &mut AppState| {
            if st.apply("timeline.framesFromLayers", &json!({"delay": frames::DEFAULT_DELAY})).is_some() {
                show_active_frame(st);
            }
        }))
        .sep()
        .choice("tl-plays", "Repeat", &LOOPS.map(|l| l.0), LOOPS.iter().position(|l| l.1 == a.plays).unwrap_or(LOOPS.len()), |st, i| set_plays(st, LOOPS[i].1))
        .icon_button("tl-delete-frame", &icons::TRASH, "Delete frame", Look::enabled(n > 1), |st| {
            delete_frame(st);
            show_active_frame(st);
        });
    if ui.is_open(TWEEN) {
        let count = Num::new(ui.s.panels.timeline.tween_count, 1.0, 100.0, "");
        let content = col()
            .padding(8.0)
            .gap(10.0)
            .child(ui.paragraph("Adds frames between the active frame and the next frame.", 200.0))
            .child(ui.prop_row("Frames to add", ui.num_field("tl-tween-count", "", count, 56.0, |st, x, _| st.panels.timeline.tween_count = x)))
            .child(ui.btn("tl-tween-add", "Add frames", Button::Primary).on_press(tween));
        ui.popover("tl-tween-card", [area.x + 200.0, area.y - 146.0], [226.0, 142.0], content, |st| st.controls.open_select = None);
    }

    let w = area.w - 2.0 * size::PAD;
    let strip_h = area.h - BAR_H - 2.0 - 32.0 - SCROLL_H;
    let content = n as f32 * FRAME_STEP;
    let hidden = (content - w).max(0.0);
    let scrolled = ui.s.panels.timeline.strip.clamp(0.0, hidden);
    let (from, to) = ((scrolled / FRAME_STEP) as usize, ((scrolled + w) / FRAME_STEP).ceil() as usize);
    let doc = ui.s.doc_size();
    let k = ((FRAME_W - 2.0) / doc[0].max(1) as f32).min((FRAME_H - 2.0) / doc[1].max(1) as f32);
    let (tw, th) = ((doc[0] as f32 * k).max(1.0).round(), (doc[1] as f32 * k).max(1.0).round());
    let pictures = thumbs(ui.s, a, from, to, ((tw * 2.0) as u32, (th * 2.0) as u32));
    let drag = ui.s.panels.timeline.grab.filter(|g| g.live).and_then(|g| match g.what {
        What::Frame(i) => Some((i, frame_target(i, g.moved, n))),
        _ => None,
    });
    let mut strip = el().key("tl-frames").role("listbox").w(w).h(strip_h).clip_rounded(0.0).hit().on_wheel(move |st: &mut AppState, ev: WheelEvent, _| {
        st.panels.timeline.strip = (scrolled - ev.dx - ev.dy).clamp(0.0, hidden);
        true
    });
    for i in from..to.min(n) {
        let f = &a.frames[i];
        let active = i == a.active;
        let mut picture = el().absolute(((FRAME_W - tw) * 0.5).round(), ((FRAME_H - th) * 0.5).round()).size(tw, th).fill(rgb(255, 255, 255));
        if let Some(px) = pictures.get(&f.id) {
            picture = picture.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill));
        }
        let lifted = drag.is_some_and(|d| d.0 == i);
        let frame = el()
            .key(format!("tl-frame-{i}"))
            .role("option")
            .help(f.name.clone())
            .size(FRAME_W, FRAME_H)
            .radius(5.0)
            .clip_rounded(5.0)
            .fill(t.control)
            .border(if active { 2.0 } else { 1.0 }, if active { t.accent } else { t.line_strong })
            .hit()
            .on_drag(move |st: &mut AppState, d: &mut Drag, _| frame_drag(st, i, d))
            .child(picture)
            .child(if lifted { el().absolute(0.0, 0.0).size(FRAME_W, FRAME_H).fill(alpha(t.panel, 0.6)).inert() } else { el().absolute(0.0, 0.0).size(1.0, 1.0).inert() });
        let delay = Num::new(to_seconds(f.delay) as f32, 0.0, 60.0, "s").step(0.05, 2).curve(3.0);
        let below = row()
            .w(FRAME_W)
            .items_center()
            .justify_between()
            .child(ui.text((i + 1).to_string(), TY_SMALL, if active { t.text } else { t.text3 }))
            .child(ui.num_field(&format!("tl-delay-{i}"), "", delay, 62.0, move |st, x, phase| set_delay(st, i, x, phase)));
        strip = strip.child(col().absolute(i as f32 * FRAME_STEP - scrolled, 8.0).w(FRAME_W).gap(6.0).child(frame).child(below));
    }
    if let Some((from, to)) = drag {
        // The line shows the new place.
        let x = (to as f32 + f32::from(u8::from(to > from))) * FRAME_STEP - scrolled - 8.0;
        strip = strip.child(el().absolute(x.max(0.0), 8.0).size(2.0, FRAME_H).radius(1.0).fill(t.accent).inert());
    }
    let mut foot = el().w(w).h(SCROLL_H);
    if hidden > 0.0 {
        let thumb = (w * w / content).max(28.0);
        let travel = (w - thumb).max(1.0);
        foot = foot.child(
            el().key("tl-strip-scroll")
                .role("scrollbar")
                .absolute(scrolled / hidden * travel, 0.0)
                .size(thumb, SCROLL_H)
                .hit()
                .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                    if d.phase == Phase::Down {
                        grab(st, What::Scroll(scrolled as f64), (hidden / travel) as f64);
                        return;
                    }
                    if let Some((Grab { what: What::Scroll(from), moved, per_px, .. }, _)) = follow_pointer(st, d) {
                        st.panels.timeline.strip = (from as f32 + moved * per_px as f32).clamp(0.0, hidden);
                    }
                })
                .child(el().absolute(0.0, 3.0).size(thumb, 4.0).radius(2.0).fill(t.track)),
        );
    }
    col()
        .w(area.w)
        .child(row().w(area.w).h(32.0).px(size::PAD).items_center().child(tools_bar.finish()))
        .child(ui.hr())
        .child(el().w(area.w).px(size::PAD).child(col().w(w).child(strip).child(foot)))
}

/// The keys of the timeline. The key map asks this function before the general shortcuts.
pub fn key(st: &mut AppState, ev: &KeyEvent) -> bool {
    let busy = st.home || st.dialog.is_some() || st.controls.typing.is_some();
    if !st.timeline_open || busy {
        return false;
    }
    // Space alone belongs to the hand tool.
    let m = &ev.mods;
    // The framework can send this key as a text or with its name.
    let space = matches!(&ev.key, KeyName::Text(t) if t == " ") || key_name(&ev.key).as_deref() == Some("space");
    if space && m.shift && !(m.alt || m.cmd || m.ctrl) {
        toggle_play(st);
        return true;
    }
    if ev.mods != rune::Mods::default() {
        return false;
    }
    // Without a selected keyframe the key belongs to the picture.
    ev.key == KeyName::Backspace && !st.panels.timeline.selected.is_empty() && delete(st)
}

// ---- Examples for screenshots and tests ----

/// The highest layer that a person can see move.
fn sample_layer(st: &AppState) -> usize {
    st.session().doc.layers.iter().rposition(|l| l.flags.visible && matches!(l.kind, LayerKind::Shape | LayerKind::Text)).unwrap_or(0)
}

fn set_value_once(st: &mut AppState, layer: u32, prop: Prop, part: usize, to: f32) {
    for phase in [Edit::Begin, Edit::Change, Edit::End] {
        set_value(st, layer, prop, part, to, phase);
    }
}

/// A layer that moves and appears in two seconds. Returns the id of the layer.
pub fn sample(st: &mut AppState) -> u32 {
    st.timeline_open = true;
    let i = sample_layer(st);
    st.select_layer(i);
    create(st, false);
    let (id, x) = (st.session().doc.layers[i].id, st.session().doc.layers[i].offset_x);
    toggle_key(st, id, Prop::Position);
    toggle_key(st, id, Prop::Opacity);
    set_value_once(st, id, Prop::Opacity, 0, 20.0);
    go(st, 2 * SECOND);
    set_value_once(st, id, Prop::Position, 0, x as f32 + 180.0);
    set_value_once(st, id, Prop::Opacity, 0, 100.0);
    st.panels.timeline.selected = vec![KeyRef { layer: id, prop: Prop::Position, time: 0 }];
    set_easing_once(st, Interp::EaseInOut);
    go(st, SECOND);
    id
}

/// Six frames in which a layer moves.
pub fn sample_frames(st: &mut AppState) {
    st.timeline_open = true;
    let i = sample_layer(st);
    st.select_layer(i);
    create(st, true);
    add_frame(st, true);
    // An edit of the document belongs to the active frame.
    st.edit_once("Move", |s| s.doc.layers[i].offset_x += 160);
    go_frame(st, 0);
    st.panels.timeline.tween_count = 4.0;
    tween(st);
    go_frame(st, 2);
}

/// A sound that becomes louder and quieter. Returns the id of the sound on the timeline.
pub fn sample_sound(st: &mut AppState) -> u32 {
    const RATE: u32 = 8000;
    let samples = (0..RATE * 3).map(|i| i as f32 / RATE as f32).map(|t| (t * 440.0 * std::f32::consts::TAU).sin() * (0.1 + 0.8 * (t * 2.6).sin().abs())).collect();
    let sound = Arc::new(Sound { name: "Waves.wav".into(), rate: RATE, channels: 1, samples });
    let mut clip = 0;
    edit(st, "Add sound", |m, _| {
        let (source, id) = (m.new_id(), m.new_id());
        let duration = sound.duration();
        m.sounds.insert(source, sound);
        m.audio.push(AudioClip { id, name: "Waves.wav".into(), sound: source, start: SECOND / 2, offset: 0, duration, gain_db: 0.0, pan: 0.0, fade_in: 0, fade_out: 0, mute: false });
        clip = id;
        Ok(())
    });
    clip
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    const LIST: &[crate::scenes::Scene] = &[
        ("timeline_keys", |s| {
            sample(s);
        }),
        ("timeline_easing", |s| {
            sample(s);
            s.controls.open_select = Some(EASE.into());
        }),
        ("timeline_sound", |s| {
            sample(s);
            s.panels.timeline.open.clear();
            sample_sound(s);
        }),
        ("timeline_zoomed", |s| {
            s.palette = Palette::Light;
            sample(s);
            set_zoom(s, 0.6);
        }),
        ("timeline_frames", sample_frames),
        ("timeline_help", |s| {
            sample(s);
            s.panels.timeline.selected.clear();
            s.controls.open_select = Some(HELP.into());
        }),
    ];
    LIST.to_vec()
}

#[cfg(test)]
mod tests {
    use rattlecraft_engine::color::Rgba8;
    use rune::{Env, Runtime};
    use rune_kit::Kit;

    use super::*;

    const ENV: Env = Env { system_dark: true, scale: 1.0 };

    fn window(setup: impl FnOnce(&mut AppState)) -> Runtime<AppState> {
        let mut st = AppState::new(true);
        setup(&mut st);
        let mut rt = Runtime::new(st, crate::shell::view, (1440.0, 900.0), ENV);
        rt.frame(0.0);
        rt
    }

    fn place(rt: &Runtime<AppState>, key: &str) -> (f32, f32) {
        rt.find(key).unwrap_or_else(|| panic!("the window has no element {key}"))
    }

    fn press(rt: &mut Runtime<AppState>, key: &str) {
        let (x, y) = place(rt, key);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        // After one second the next press at this place is not a double press.
        rt.frame(1.0);
    }

    fn drag_from(rt: &mut Runtime<AppState>, x: f32, y: f32, by: f32) {
        rt.pointer_down(x, y);
        rt.frame(0.0);
        for k in 1..=4 {
            rt.pointer_move(x + by * k as f32 / 4.0, y);
            rt.frame(0.0);
        }
        rt.pointer_up(x + by, y);
        rt.frame(0.0);
    }

    fn drag(rt: &mut Runtime<AppState>, key: &str, by: f32) {
        let (x, y) = place(rt, key);
        drag_from(rt, x, y, by);
    }

    fn read<T>(rt: &Runtime<AppState>, f: impl FnOnce(&AppState) -> T) -> T {
        f(&rt.state)
    }

    fn undo(rt: &mut Runtime<AppState>) {
        rt.update(|s, _| {
            s.cmd("edit.undo");
        });
    }

    /// Sends Backspace to the timeline. True when the timeline uses the key.
    fn backspace(rt: &mut Runtime<AppState>) -> bool {
        let mut used = false;
        rt.update(|s, _| used = key(s, &KeyEvent { key: KeyName::Backspace, mods: Default::default() }));
        used
    }

    fn times(s: &AppState, layer: u32, prop: Prop) -> Vec<Ticks> {
        let Timeline::Video(v) = &s.session().v5.motion.timeline else { return Vec::new() };
        v.clips.get(&layer).and_then(|c| c.tracks.get(&prop)).map(|t| t.keys().iter().map(|k| k.time).collect()).unwrap_or_default()
    }

    fn steps(s: &AppState) -> usize {
        s.session().past.len()
    }

    #[test]
    fn the_keyframe_button_adds_a_keyframe_and_undo_removes_it() {
        let mut id = 0;
        let mut rt = window(|s| {
            s.timeline_open = true;
            let i = sample_layer(s);
            s.select_layer(i);
            create(s, false);
            id = s.session().doc.layers[i].id;
        });
        let before = read(&rt, steps);
        press(&mut rt, &format!("tl-add-{id}-position"));
        assert_eq!(read(&rt, |s| times(s, id, Prop::Position)), [0]);
        assert_eq!(read(&rt, steps), before + 1);
        undo(&mut rt);
        assert!(read(&rt, |s| times(s, id, Prop::Position)).is_empty());
    }

    #[test]
    fn a_drag_moves_a_keyframe_in_one_undo_step() {
        let mut id = 0;
        let mut rt = window(|s| id = sample(s));
        let before = read(&rt, steps);
        drag(&mut rt, &format!("tl-key-{id}-position-1"), 60.0);
        let moved = read(&rt, |s| times(s, id, Prop::Position));
        assert_eq!(moved.len(), 2);
        assert!(moved[1] > 2 * SECOND, "{moved:?}");
        assert_eq!(read(&rt, |s| s.panels.timeline.selected.clone()), [KeyRef { layer: id, prop: Prop::Position, time: moved[1] }]);
        assert_eq!(read(&rt, steps), before + 1);
        undo(&mut rt);
        assert_eq!(read(&rt, |s| times(s, id, Prop::Position)), [0, 2 * SECOND]);
    }

    #[test]
    fn a_press_selects_a_keyframe_and_backspace_removes_it() {
        let mut id = 0;
        let mut rt = window(|s| id = sample(s));
        press(&mut rt, &format!("tl-key-{id}-opacity-1"));
        assert_eq!(read(&rt, |s| s.panels.timeline.selected.clone()), [KeyRef { layer: id, prop: Prop::Opacity, time: 2 * SECOND }]);
        assert!(backspace(&mut rt));
        assert_eq!(read(&rt, |s| times(s, id, Prop::Opacity)), [0]);
        // Without a selected keyframe the key does nothing here.
        assert!(!backspace(&mut rt));
    }

    #[test]
    fn the_easing_list_changes_the_movement() {
        let mut id = 0;
        let mut rt = window(|s| id = sample(s));
        let at_one_second = |s: &AppState| match &s.session().v5.motion.timeline {
            Timeline::Video(v) => v.clip(id).value_at(Prop::Position, SECOND / 2),
            _ => None,
        };
        let eased = read(&rt, at_one_second);
        let before = read(&rt, steps);
        press(&mut rt, EASE);
        press(&mut rt, "tl-ease-1");
        let held = read(&rt, at_one_second);
        assert!(held.is_some() && held != eased);
        assert_eq!(read(&rt, steps), before + 1);
        let first = read(&rt, |s| match &s.session().v5.motion.timeline {
            Timeline::Video(v) => v.clip(id).value_at(Prop::Position, 0),
            _ => None,
        });
        assert_eq!(held, first, "hold keeps the value until the next keyframe");
    }

    #[test]
    fn a_drag_of_the_curve_handle_makes_a_custom_curve() {
        let mut rt = window(|s| {
            sample(s);
            s.controls.open_select = Some(EASE.into());
        });
        let before = read(&rt, steps);
        drag(&mut rt, "tl-handle-0", 30.0);
        let easing = read(&rt, |s| match &s.session().v5.motion.timeline {
            Timeline::Video(v) => easing_of(v, &s.panels.timeline.selected),
            _ => None,
        });
        assert!(matches!(easing, Some(Interp::Bezier(h)) if h[0] > 0.6), "{easing:?}");
        assert_eq!(read(&rt, steps), before + 1);
    }

    #[test]
    fn a_drag_on_the_ruler_changes_the_picture_but_not_the_history() {
        let mut rt = window(|s| {
            sample(s);
            go(s, 0);
        });
        let before = read(&rt, steps);
        let first = read(&rt, |s| s.flat().data.clone());
        // The ruler is as wide as the time area, so its center is near the middle of the five seconds.
        let (x, y) = place(&rt, "tl-ruler");
        drag_from(&mut rt, x - 60.0, y + 6.0, 60.0);
        let time = read(&rt, |s| match &s.session().v5.motion.timeline {
            Timeline::Video(v) => v.current,
            _ => 0,
        });
        assert!((2 * SECOND..3 * SECOND).contains(&time), "{time}");
        assert!(read(&rt, |s| s.flat().data != first));
        assert!(read(&rt, |s| s.override_view.is_none()));
        assert_eq!(read(&rt, steps), before);
    }

    #[test]
    fn a_drag_of_the_bar_moves_and_trims_the_layer() {
        let mut id = 0;
        let mut rt = window(|s| id = sample(s));
        let clip = |s: &AppState| match &s.session().v5.motion.timeline {
            Timeline::Video(v) => (v.clip(id).start, v.clip(id).end()),
            _ => (0, 0),
        };
        let (x, y) = place(&rt, &format!("tl-clip-{id}"));
        drag_from(&mut rt, x, y, 80.0);
        let moved = read(&rt, clip);
        assert!(moved.0 > 0 && moved.1 - moved.0 == 5 * SECOND, "{moved:?}");
        undo(&mut rt);
        rt.frame(0.0);
        assert_eq!(read(&rt, clip), (0, 5 * SECOND));
        // The left end of the bar is at the free space before the time zero.
        let left = read(&rt, |s| area(s).x) + LEFT + 1.0 + PAD_X + 2.0;
        drag_from(&mut rt, left, y, 80.0);
        let trimmed = read(&rt, clip);
        assert!(trimmed.0 > 0 && trimmed.1 == 5 * SECOND, "{trimmed:?}");
    }

    #[test]
    fn a_drag_changes_the_order_of_the_frames() {
        let mut rt = window(sample_frames);
        let ids = |s: &AppState| match &s.session().v5.motion.timeline {
            Timeline::Frames(a) => a.frames.iter().map(|f| f.id).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let before = read(&rt, ids);
        assert_eq!(before.len(), 6);
        drag(&mut rt, "tl-frame-0", FRAME_STEP);
        let after = read(&rt, ids);
        assert_eq!((after[0], after[1]), (before[1], before[0]));
        press(&mut rt, "tl-duplicate-frame");
        assert_eq!(read(&rt, ids).len(), 7);
    }

    #[test]
    fn a_sound_has_a_waveform_and_moves() {
        let mut id = 0;
        let mut rt = window(|s| {
            // Only few rows, so that the sound is visible without scrolling.
            s.edit_once("Few layers", |s| s.doc.layers.truncate(2));
            sample(s);
            s.panels.timeline.open.clear();
            id = sample_sound(s);
        });
        let start = |s: &AppState| s.session().v5.motion.audio[0].start;
        assert!(read(&rt, |s| s.panels.timeline.waves.borrow().values().any(Option::is_some)));
        drag(&mut rt, &format!("tl-sound-{id}"), 40.0);
        assert!(read(&rt, start) > SECOND / 2);
        press(&mut rt, &format!("tl-mute-{id}"));
        assert!(read(&rt, |s| s.session().v5.motion.audio[0].mute));
    }

    #[test]
    fn unusual_documents_have_a_view() {
        for layers in [0, 1] {
            let mut session = StudioSession::new_blank("Small", 1, 1, Rgba8::white());
            session.doc.layers.truncate(layers);
            let mut st = AppState::new(true);
            st.add_doc(session);
            st.timeline_open = true;
            let kit = Kit::neutral(true);
            for frames in [false, true] {
                let _ = view(&Ui::new(&st, &kit, [1440.0, 900.0]));
                create(&mut st, frames);
                let _ = view(&Ui::new(&st, &kit, [1440.0, 900.0]));
                jump(&mut st, Jump::Forward);
                play_for(&mut st, 0.5);
                st.apply("timeline.delete", &json!({}));
            }
        }
    }

    #[test]
    fn labels_of_the_ruler_have_space() {
        for fps in [10.0, 23.976, 24.0, 25.0, 29.97, 30.0, 60.0] {
            let rate = FrameRate::from_f64(fps).unwrap();
            for per_px in [SECOND as f64 / 700.0, SECOND as f64 / 60.0, SECOND as f64 / 4.0, SECOND as f64 * 9.0] {
                let (major, minor) = ticks(rate, per_px);
                assert!(rate.frame_start(major) as f64 / per_px >= 64.0, "{fps} {per_px}");
                assert_eq!(major % minor, 0);
            }
        }
        let rate = FrameRate::from_f64(24.0).unwrap();
        assert_eq!((tick_label(rate, 12), tick_label(rate, 48), tick_label(rate, 24 * 3661)), ("12f".into(), "0:02".into(), "1:01:01".into()));
    }

    /// Runs the clock for `seconds` with 60 steps for each second.
    fn play_for(st: &mut AppState, seconds: f64) {
        toggle_play(st);
        for i in 0..=(seconds * 60.0) as usize {
            tick(st, i as f64 / 60.0);
        }
    }

    #[test]
    fn an_edit_a_window_and_a_drag_stop_the_playback() {
        let stops: [fn(&mut AppState); 5] = [
            |s| {
                s.cmd("layer.new.layer");
            },
            |s| s.timeline_open = false,
            crate::dialogs::video::open,
            |s| jump(s, Jump::Back),
            |s| s.edit_layer("Opacity", Edit::Begin, false, |_| {}),
        ];
        for (i, stop) in stops.into_iter().enumerate() {
            let mut st = AppState::new(true);
            sample(&mut st);
            play_for(&mut st, 0.2);
            assert!(is_playing(&st) && st.override_view.is_some());
            stop(&mut st);
            assert!(tick(&mut st, 0.3).is_none() && !is_playing(&st), "{i}");
            assert!(st.override_view.is_none(), "{i}: the stage must show the document");
        }
    }

    #[test]
    fn shift_and_space_play_and_stop() {
        let mut st = AppState::new(true);
        sample(&mut st);
        let mut ev = KeyEvent { key: KeyName::Text(" ".into()), mods: Default::default() };
        assert!(!key(&mut st, &ev), "space alone is the hand tool");
        ev.mods.shift = true;
        assert!(key(&mut st, &ev) && is_playing(&st));
        assert!(key(&mut st, &ev) && !is_playing(&st));
    }

    #[test]
    fn frames_without_a_duration_do_not_use_all_the_time_of_the_computer() {
        let mut st = AppState::new(true);
        sample_frames(&mut st);
        for i in 0..6 {
            [Edit::Begin, Edit::Change, Edit::End].into_iter().for_each(|p| set_delay(&mut st, i, 0.0, p));
        }
        go_frame(&mut st, 0);
        toggle_play(&mut st);
        assert!(tick(&mut st, 0.0).is_some_and(|d| d >= Duration::from_millis(4)));
        tick(&mut st, 0.25);
        assert_eq!(st.session().v5.motion.frames().map(|a| a.active), Ok(2));
    }

    #[test]
    fn the_sound_of_the_playback_is_a_file_that_disappears() {
        let mut st = AppState::new(true);
        sample(&mut st);
        sample_sound(&mut st);
        let m = synced(&st);
        let mix = mix_area(&m, SECOND, (0, 5 * SECOND), true).unwrap();
        let (first, again) = (mix.first.clone(), mix.again.clone());
        let length = |f: &Path| audio::read_wav("mix", &std::fs::read(f).unwrap()).unwrap().duration();
        assert_eq!((length(&first), length(&again)), (4 * SECOND, 5 * SECOND));
        drop(mix);
        assert!(!first.exists() && !again.exists());
        // A muted sound needs no player.
        let mut muted = m.clone();
        muted.audio.iter_mut().for_each(|c| c.mute = true);
        assert!(SoundOutput::new(&muted, 0, (0, SECOND), false).is_none());
    }

    #[test]
    fn play_follows_the_clock_and_stops_at_the_end() {
        let mut st = AppState::new(true);
        st.home = false;
        sample(&mut st);
        set_plays(&mut st, 1);
        jump(&mut st, Jump::First);
        play_for(&mut st, 1.0);
        let current = |st: &AppState| if let Timeline::Video(v) = &st.session().v5.motion.timeline { v.current } else { -1 };
        assert!(is_playing(&st) && (current(&st) - SECOND).abs() <= SECOND / 10, "{}", current(&st));
        assert_eq!(tick(&mut st, 3600.0), None);
        assert!(!is_playing(&st) && st.override_view.is_none());
        // A second press on Play starts at the first frame again.
        toggle_play(&mut st);
        tick(&mut st, 0.0);
        assert_eq!(current(&st), 0);
        assert!(stop_play(&mut st) && tick(&mut st, 1.0).is_none());
    }
}
