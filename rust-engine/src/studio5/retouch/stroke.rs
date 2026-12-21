//! One pipeline for all interactive tools: begin, add samples, finish or cancel.
//!
//! The UI holds a [`Stroke`] while the pointer is down. A command is the same stroke with all
//! points at once, so a script and the pointer give the same pixels.

use rayon::prelude::*;
use serde_json::{Value, json};

use crate::rt_core::geom::Rect;
use crate::session::StudioSession;

use super::brush::{Dab, DabEngine, Sample, parse_point, parse_points};
use super::canvas::{BYTE, Bounds, CLEAR, Change, Plane, Px, Target, Tiles};

/// A pixel loop with fewer pixels runs in one thread, because the threads cost more time.
pub const PARALLEL_PIXELS: usize = 32 * 1024;

/// A tool that paints with brush tip positions.
pub trait DabTool: Send {
    /// Runs once with the first sample of the stroke, also if it is outside the canvas.
    fn start(&mut self, _target: &mut Target, _first: Sample) -> Result<(), String> {
        Ok(())
    }

    /// Handles new dabs. Returns the area with new pixels.
    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String>;

    /// Runs after the last dab. The value is an object with more results for the caller.
    fn finish(&mut self, _target: &mut Target, _session: &mut StudioSession) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

/// A tool that uses the pointer positions of a drag, for example the gradient tool.
pub trait DragTool: Send {
    fn drag(&mut self, target: &mut Target, session: &mut StudioSession, samples: &[Sample]) -> Result<Bounds, String>;

    fn finish(&mut self, target: &mut Target, session: &mut StudioSession) -> Result<Value, String>;
}

pub enum Driver {
    Brush { engine: Box<dyn DabEngine>, tool: Box<dyn DabTool> },
    Drag(Box<dyn DragTool>),
}

/// A tool that is ready to run.
pub struct Opened {
    /// The name of the undo step.
    pub label: &'static str,
    pub target: Target,
    pub driver: Driver,
}

impl Opened {
    pub fn brush(label: &'static str, target: Target, engine: impl DabEngine + 'static, tool: impl DabTool + 'static) -> Self {
        Self { label, target, driver: Driver::Brush { engine: Box::new(engine), tool: Box::new(tool) } }
    }

    pub fn drag(label: &'static str, target: Target, tool: impl DragTool + 'static) -> Self {
        Self { label, target, driver: Driver::Drag(Box::new(tool)) }
    }
}

/// Opens the target and builds a tool for it. If `f` fails, the layer gets its old content.
pub fn with_target<T>(
    session: &mut StudioSession,
    plane: Plane,
    f: impl FnOnce(&mut StudioSession, &mut Target) -> Result<T, String>,
) -> Result<(Target, T), String> {
    let mut target = Target::open(session, plane)?;
    match f(session, &mut target) {
        Ok(t) => Ok((target, t)),
        Err(e) => {
            target.cancel(session);
            Err(e)
        }
    }
}

/// One stroke of a tool.
///
/// Call [`Stroke::finish`] or [`Stroke::cancel`] at the end. Until then the layer shows the
/// new pixels, but the undo history has no step for them.
pub struct Stroke {
    label: &'static str,
    target: Target,
    driver: Driver,
    points: u64,
    dabs: u64,
}

impl Stroke {
    /// Starts the tool with the command id `id`. `params` are the parameters of the command
    /// without the points.
    pub fn begin(session: &mut StudioSession, id: &str, params: &Value) -> Result<Stroke, String> {
        let o = super::open_tool(session, id, params)?;
        Ok(Stroke { label: o.label, target: o.target, driver: o.driver, points: 0, dabs: 0 })
    }

    /// Starts a tool with another brush engine. The engine replaces the round brush.
    pub fn begin_with_engine(session: &mut StudioSession, id: &str, params: &Value, brush: Box<dyn DabEngine>) -> Result<Stroke, String> {
        let mut s = Self::begin(session, id, params)?;
        match &mut s.driver {
            Driver::Brush { engine, .. } => *engine = brush,
            Driver::Drag(_) => {
                s.cancel(session);
                return Err(format!("The tool {id} does not use a brush"));
            }
        }
        Ok(s)
    }

    /// Handles one pointer sample. Returns the rectangle of the canvas that needs a repaint.
    pub fn add(&mut self, session: &mut StudioSession, sample: Sample) -> Result<Option<Rect>, String> {
        self.add_all(session, &[sample])
    }

    /// Handles many samples. The result has the same pixels as one call for each sample.
    pub fn add_all(&mut self, session: &mut StudioSession, samples: &[Sample]) -> Result<Option<Rect>, String> {
        let first = (self.points == 0).then(|| samples.first().copied()).flatten();
        self.points += samples.len() as u64;
        let (target, count) = (&mut self.target, &mut self.dabs);
        let mut changed = Bounds::EMPTY;
        match &mut self.driver {
            Driver::Drag(tool) => {
                for s in samples {
                    s.checked()?;
                }
                changed = tool.drag(target, session, samples)?;
            }
            Driver::Brush { engine, tool } => {
                let clip = target.canvas;
                if let Some(first) = first {
                    tool.start(target, first.checked()?)?;
                }
                let mut batch = Batch::default();
                for s in samples {
                    engine.feed(*s, clip, &mut |d| {
                        *count += 1;
                        if !batch.accepts(&d) {
                            changed = changed.union(tool.dabs(target, session, &batch.dabs)?);
                            batch = Batch::default();
                        }
                        batch.push(d);
                        Ok(())
                    })?;
                }
                if !batch.dabs.is_empty() {
                    changed = changed.union(tool.dabs(target, session, &batch.dabs)?);
                }
            }
        }
        Ok(changed.intersect(self.target.canvas).to_rect())
    }

    /// Ends the stroke with one undo step. A stroke that changed nothing adds no step.
    pub fn finish(mut self, session: &mut StudioSession) -> Result<Value, String> {
        let extra = match &mut self.driver {
            Driver::Brush { tool, .. } => tool.finish(&mut self.target, session),
            Driver::Drag(tool) => tool.finish(&mut self.target, session),
        };
        let extra = match extra {
            Ok(v) => v,
            Err(e) => {
                self.target.cancel(session);
                return Err(e);
            }
        };
        let change = self.target.commit(session, self.label)?;
        let mut out = report(change);
        if matches!(self.driver, Driver::Brush { .. }) {
            out["points"] = json!(self.points);
            out["dabs"] = json!(self.dabs);
        }
        merge(&mut out, extra);
        Ok(out)
    }

    /// Ends the stroke and sets the old pixels.
    pub fn cancel(self, session: &mut StudioSession) {
        self.target.cancel(session);
    }

    pub fn target(&self) -> &Target {
        &self.target
    }
}

/// The result of a tool in JSON.
pub fn report(c: Change) -> Value {
    json!({"changedPixels": c.pixels, "area": c.area.json()})
}

/// Copies the keys of `extra` into `out`.
pub fn merge(out: &mut Value, extra: Value) {
    if let (Value::Object(o), Value::Object(e)) = (out, extra) {
        o.extend(e);
    }
}

/// Runs a tool as a command.
pub fn run(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let points = drag_offset(params)?.map_or_else(|| parse_points(params), Ok)?;
    let mut stroke = Stroke::begin(session, id, params)?;
    match stroke.add_all(session, &points) {
        Ok(_) => stroke.finish(session),
        Err(e) => {
            stroke.cancel(session);
            Err(e)
        }
    }
}

/// `offset` [dx, dy] is a short form for a drag with two points.
fn drag_offset(params: &Value) -> Result<Option<Vec<Sample>>, String> {
    let Some(v) = params.get("offset").filter(|v| !v.is_null()) else { return Ok(None) };
    let to = parse_point(v).map_err(|e| format!("`offset`: {e}"))?;
    Ok(Some(vec![Sample::new(0.0, 0.0), to]))
}

/// Dabs that a tool renders together.
#[derive(Default)]
struct Batch {
    dabs: Vec<Dab>,
    area: Bounds,
    pixels: usize,
}

impl Batch {
    /// One rendering step for many dabs is fast if their common rectangle is mostly full.
    fn accepts(&self, d: &Dab) -> bool {
        let sum = self.pixels + d.area.area();
        self.dabs.is_empty() || (sum <= 1 << 22 && self.area.union(d.area).area() <= 4 * sum + 65_536)
    }

    fn push(&mut self, d: Dab) {
        self.area = self.area.union(d.area);
        self.pixels += d.area.area();
        self.dabs.push(d);
    }
}

/// The union of the areas of all dabs.
pub fn dabs_area(dabs: &[Dab]) -> Bounds {
    dabs.iter().fold(Bounds::EMPTY, |a, d| a.union(d.area))
}

/// Runs `f(row index, row)` for each row of `data`, in parallel for a large buffer.
pub fn rows_mut<T: Send>(data: &mut [T], stride: usize, pixels: usize, f: impl Fn(usize, &mut [T]) + Sync + Send) {
    if stride == 0 {
        return;
    }
    if pixels >= PARALLEL_PIXELS {
        data.par_chunks_mut(stride).enumerate().for_each(|(j, row)| f(j, row));
    } else {
        data.chunks_mut(stride).enumerate().for_each(|(j, row)| f(j, row));
    }
}

/// One row of a result: the inputs of [`Effect::apply_row`].
pub struct Row<'a> {
    pub y: i32,
    pub x0: i32,
    /// The pixels before the stroke.
    pub before: &'a [Px],
    /// The values that the dabs added, `channels` for each pixel.
    pub state: &'a [f32],
    /// The weight of the selection.
    pub selection: &'a [f32],
    pub alpha_lock: bool,
}

/// A tool whose result depends only on the pixels before the stroke and on the paint that
/// the dabs added. The number of steps in which the caller adds the points has no effect.
pub trait Effect: Send + Sync {
    /// The number of state values for each pixel. The first value is zero where nothing changes.
    fn channels(&self) -> usize {
        1
    }

    /// Runs once with the first sample of the stroke.
    fn start(&mut self, _target: &Target, _first: Sample) -> Result<(), String> {
        Ok(())
    }

    fn begin_dab(&mut self, _target: &Target, _dab: &Dab) -> Result<(), String> {
        Ok(())
    }

    /// Adds one row of a dab to the state. `before` is empty unless `reads_before` is true.
    fn stamp_row(&self, _y: i32, _x0: i32, cover: &[f32], _before: &[Px], state: &mut [f32]) {
        for (s, c) in state.iter_mut().zip(cover) {
            *s += (1.0 - *s) * c;
        }
    }

    /// True if `stamp_row` needs the pixels before the stroke.
    fn reads_before(&self) -> bool {
        false
    }

    /// Computes the new pixels. `out` contains the pixels before the stroke at the start.
    fn apply_row(&self, row: &Row, out: &mut [Px]);

    fn finish(&mut self, _target: &Target, _session: &mut StudioSession) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

/// Runs an [`Effect`] as a [`DabTool`].
pub struct EffectTool<E> {
    effect: E,
    state: Tiles,
}

impl<E: Effect> EffectTool<E> {
    pub fn new(effect: E) -> Self {
        let state = Tiles::new(effect.channels());
        Self { effect, state }
    }
}

/// Adds one dab to a sparse state buffer.
pub fn stamp<E: Effect + ?Sized>(effect: &E, target: &Target, state: &mut Tiles, dab: &Dab) {
    let (w, ch) = (dab.area.w(), effect.channels());
    let mut data = state.load(dab.area);
    rows_mut(&mut data, w * ch, dab.area.area(), |j, row| {
        let y = dab.area.y0 + j as i32;
        let mut before = Vec::new();
        if effect.reads_before() {
            before.resize(w, CLEAR);
            target.before.read_row(y, dab.area.x0, &mut before);
        }
        effect.stamp_row(y, dab.area.x0, &dab.cover[j * w..(j + 1) * w], &before, row);
    });
    state.store(dab.area, &data, |_, _| {});
}

/// Renders the state of an effect into the layer.
pub fn render<E: Effect + ?Sized>(effect: &E, target: &mut Target, session: &mut StudioSession, state: &Tiles, area: Bounds) -> Result<(), String> {
    let ch = state.channels();
    let before = target.before.clone();
    let alpha_lock = target.alpha_lock;
    let selection = target.selection().cloned();
    target.render(session, area, &|y, x0, out| {
        let n = out.len();
        before.read_row(y, x0, out);
        let mut values = vec![0.0; n * ch];
        state.read_row(y, x0, &mut values);
        if values.iter().step_by(ch).all(|v| *v == 0.0) {
            return;
        }
        let mut weight = vec![1.0; n];
        if let Some(m) = &selection {
            for (i, o) in weight.iter_mut().enumerate() {
                *o = BYTE[m.get((x0 + i as i32) as u32, y as u32) as usize];
            }
        }
        let old = out.to_vec();
        effect.apply_row(&Row { y, x0, before: &old, state: &values, selection: &weight, alpha_lock }, out);
    })
}

impl<E: Effect> DabTool for EffectTool<E> {
    fn start(&mut self, target: &mut Target, first: Sample) -> Result<(), String> {
        self.effect.start(target, first)
    }

    fn dabs(&mut self, target: &mut Target, session: &mut StudioSession, dabs: &[Dab]) -> Result<Bounds, String> {
        for d in dabs {
            self.effect.begin_dab(target, d)?;
            stamp(&self.effect, target, &mut self.state, d);
        }
        let area = dabs_area(dabs);
        render(&self.effect, target, session, &self.state, area)?;
        Ok(area)
    }

    fn finish(&mut self, target: &mut Target, session: &mut StudioSession) -> Result<Value, String> {
        self.effect.finish(target, session)
    }
}
