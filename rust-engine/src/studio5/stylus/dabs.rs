//! From pen samples to dabs: pressure rules, smoothing, the path, the spacing and the dynamics.
//!
//! [`Dabs`] is an iterator. A tool pushes samples into it and takes the dabs that are final.
//! Each stage works sample by sample, so the dabs do not depend on how the caller splits the
//! samples into calls.

use std::collections::VecDeque;
use std::sync::Arc;

use super::bristle::{BristlePose, Bristles};
use super::brush::{Brush, Control, Dynamic, Tip, TipSelect};
use super::curve::PressureCurve;
use super::erodible::{Erodible, Wear};
use super::pen::{PenSample, PointerType};
use super::stamp::{DabTip, SPAN, Stamp, Strand, TextureMap, add_noise, combine, mul};
use super::symmetry::Map;
use super::util::{IRect, hash01};

/// The largest number of dabs in one stroke. It limits the time for damaged input.
pub const MAX_DABS: u32 = 1_000_000;
/// Dabs for each second while the pen does not move, for a brush with build-up.
const BUILD_UP_RATE: f32 = 30.0;
/// Two positions with a smaller distance are the same position.
const SAME: f32 = 0.02;

/// Pressure of a device that does not measure it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseRule {
    /// Full pressure.
    #[default]
    Constant,
    /// A fast movement gives less pressure, and the pressure increases at the start.
    Velocity,
}

/// The settings of one stroke that are not part of the brush.
#[derive(Clone, Debug)]
pub struct DabOptions {
    pub curve: Arc<PressureCurve>,
    pub mouse: MouseRule,
    /// Screen pixels for each document pixel.
    pub zoom: f32,
    /// Straight lines between the samples instead of a curve.
    pub linear: bool,
    /// Full or no coverage for each pixel, as for the pencil.
    pub aliased: bool,
    /// The same seed gives the same random values.
    pub seed: u32,
    /// Foreground and background color, encoded sRGB from 0 to 1.
    pub color: [f32; 3],
    pub background: [f32; 3],
    /// The worn tip of an earlier stroke.
    pub wear: Option<Wear>,
}

impl Default for DabOptions {
    fn default() -> Self {
        Self {
            curve: Arc::new(PressureCurve::default()),
            mouse: MouseRule::Constant,
            zoom: 1.0,
            linear: false,
            aliased: false,
            seed: 1,
            color: [0.0; 3],
            background: [1.0; 3],
            wear: None,
        }
    }
}

/// One mark of the brush with all dynamics applied.
#[derive(Clone, Debug)]
pub struct Dab {
    /// Number of the dab in the stroke.
    pub index: u32,
    /// Centre in document pixels.
    pub x: f32,
    pub y: f32,
    /// Diameter in pixels.
    pub size: f32,
    /// Degrees, counterclockwise.
    pub angle: f32,
    /// Height of the tip relative to the width, 0 to 1.
    pub roundness: f32,
    /// Pressure after the pressure curve.
    pub pressure: f32,
    /// Direction of the stroke in radians, clockwise on the screen from the positive x axis.
    pub direction: f32,
    /// Length of the stroke up to this dab, in pixels.
    pub distance: f32,
    pub time: f64,
    /// Limit of the coverage in this place, 0 to 1. The opacity of the brush is not included.
    pub opacity: f32,
    /// Part of the paint that one dab adds, 0 to 1. The flow of the brush is included.
    pub flow: f32,
    pub wetness: f32,
    pub mix: f32,
    pub color: [f32; 3],
    /// Depth of the texture, 0 to 1.
    pub depth: f32,
    pub tip: DabTip,
    /// Maps tip coordinates (radius 1) to pixels, relative to the centre.
    pub matrix: [f32; 4],
    pub aliased: bool,
    /// Seed of the noise, if the brush has noise.
    pub noise: Option<u32>,
}

/// The coverage of one dab as pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DabMask {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    /// Coverage from 0 to 1, row by row. Opacity and flow are not included.
    pub data: Vec<f32>,
}

impl Dab {
    /// The dab at the position of a symmetry copy.
    pub fn stamp(&self, map: &Map) -> Option<Stamp> {
        let ((x, y), j) = map.apply(self.x, self.y)?;
        if let DabTip::Bristles(strands) = &self.tip {
            if *map == Map::IDENTITY {
                return Stamp::new(&self.tip, (x, y), self.matrix, self.aliased);
            }
            let k = (j[0] * j[3] - j[1] * j[2]).abs().sqrt();
            let moved: Vec<Strand> = strands
                .iter()
                .filter_map(|s| {
                    let (((x0, y0), _), ((x1, y1), _)) = (map.apply(s.x0, s.y0)?, map.apply(s.x1, s.y1)?);
                    Some(Strand { x0, y0, x1, y1, radius: s.radius * k, alpha: s.alpha })
                })
                .collect();
            return Stamp::new(&DabTip::Bristles(Arc::new(moved)), (x, y), self.matrix, self.aliased);
        }
        Stamp::new(&self.tip, (x, y), mul(j, self.matrix), self.aliased)
    }

    /// Writes the coverage of one row with noise and with the texture of each tip.
    pub fn cover_row(&self, stamp: &Stamp, texture: Option<&TextureMap>, y: i32, x0: i32, out: &mut [f32]) {
        stamp.cover_row(y, x0, out);
        if let Some(seed) = self.noise {
            add_noise(y, x0, seed, out);
        }
        if let Some(t) = texture {
            let mut p = [0.0f32; SPAN];
            let p = &mut p[..out.len()];
            t.row(x0, y, p);
            for (o, p) in out.iter_mut().zip(p.iter()) {
                *o = combine(t.mode, *o, *p, self.depth);
            }
        }
    }
}

/// A position on the path with the state of the pen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Node {
    x: f32,
    y: f32,
    pressure: f32,
    /// Horizontal part of the direction of the pen, with a length from 0 to 1.
    lean: Option<(f32, f32)>,
    /// Degrees.
    twist: Option<f32>,
    /// -1 to 1.
    wheel: Option<f32>,
    time: f64,
    /// Pixels for each millisecond.
    speed: f32,
}

impl Node {
    fn distance(&self, o: &Node) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }

    fn at(mut self, x: f32, y: f32) -> Self {
        (self.x, self.y) = (x, y);
        self
    }

    fn mix(&self, o: &Node, t: f32) -> Node {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Node {
            x: l(self.x, o.x),
            y: l(self.y, o.y),
            pressure: l(self.pressure, o.pressure),
            lean: match (self.lean, o.lean) {
                (Some(a), Some(b)) => Some((l(a.0, b.0), l(a.1, b.1))),
                (a, b) => b.or(a),
            },
            twist: match (self.twist, o.twist) {
                // The shorter way around the circle.
                (Some(a), Some(b)) => Some((a + ((b - a + 540.0).rem_euclid(360.0) - 180.0) * t).rem_euclid(360.0)),
                (a, b) => b.or(a),
            },
            wheel: match (self.wheel, o.wheel) {
                (Some(a), Some(b)) => Some(l(a, b)),
                (a, b) => b.or(a),
            },
            time: self.time + (o.time - self.time) * t as f64,
            speed: l(self.speed, o.speed),
        }
    }

    /// 0 for a vertical pen, 1 for a flat pen.
    fn tilt(&self) -> Option<f32> {
        self.lean.map(|l| l.0.hypot(l.1).min(1.0).asin() * std::f32::consts::FRAC_2_PI)
    }
}

/// Moves the brush behind the pen.
#[derive(Clone, Debug)]
struct Smoother {
    /// Length in document pixels: the delay, or the string.
    length: f32,
    /// Time in milliseconds in which the brush moves to a pen that stopped. 0 is off.
    catch_up: f32,
    string: bool,
    end: bool,
    pen: Option<Node>,
    brush: Node,
    /// The string is tight or the mode has no string.
    moved: bool,
}

impl Smoother {
    fn new(b: &Brush, zoom: f32) -> Self {
        let s = &b.smoothing;
        let zoom = if s.adjust_for_zoom && zoom.is_finite() && zoom > 0.0 { zoom.clamp(0.01, 64.0) } else { 1.0 };
        Self {
            length: s.amount * if s.pulled_string { 1.5 } else { 0.8 } / zoom,
            catch_up: if s.catch_up && !s.pulled_string { 60.0 + 3.0 * s.amount } else { 0.0 },
            string: s.pulled_string,
            end: s.catch_up_end,
            pen: None,
            brush: Node::default(),
            moved: false,
        }
    }

    fn push(&mut self, p: Node, out: &mut Vec<Node>) {
        if self.length <= 0.0 {
            out.push(p);
            return;
        }
        let Some(from) = self.pen.replace(p) else {
            self.brush = p;
            if !self.string {
                self.moved = true;
                out.push(p);
            }
            return;
        };
        let d = from.distance(&p);
        if self.string {
            // Short steps give the exact curve of a pulled weight.
            let n = (d / (self.length * 0.125)).ceil().clamp(1.0, 512.0) as usize;
            for i in 1..=n {
                let q = from.mix(&p, i as f32 / n as f32);
                let far = self.brush.distance(&q);
                if far > self.length {
                    if !self.moved {
                        self.moved = true;
                        out.push(self.brush);
                    }
                    let k = (far - self.length) / far;
                    let (x, y) = (self.brush.x + (q.x - self.brush.x) * k, self.brush.y + (q.y - self.brush.y) * k);
                    self.brush = q.at(x, y);
                    out.push(self.brush);
                }
            }
            return;
        }
        let dt = (p.time - from.time).max(0.0) as f32;
        let total = d / self.length + if self.catch_up > 0.0 { dt / self.catch_up } else { 0.0 };
        if total <= 1e-6 {
            // The position stays, but the state of the pen can change.
            let b = self.brush;
            self.brush = p.at(b.x, b.y);
            out.push(self.brush);
            return;
        }
        // Exact solution of a delay of the first order for a pen that moves on a line.
        let n = (total / 0.25).ceil().clamp(1.0, 64.0) as usize;
        let e = total / n as f32;
        let keep = (-e).exp();
        let mut a = from;
        for i in 1..=n {
            let b = from.mix(&p, i as f32 / n as f32);
            let part = (1.0 - keep) / e;
            let f = |q: f32, a: f32, b: f32| b - (b - a) * part + (q - a) * keep;
            let (x, y) = (f(self.brush.x, a.x, b.x), f(self.brush.y, a.y, b.y));
            let mut next = self.brush.mix(&b, 1.0 - keep).at(x, y);
            next.time = b.time;
            self.brush = next;
            out.push(next);
            a = b;
        }
    }

    /// Writes the last positions. A string that was never tight still gives one mark.
    fn finish(&mut self, out: &mut Vec<Node>) {
        let Some(p) = self.pen.take() else { return };
        if !self.moved {
            out.push(self.brush);
        }
        if self.end && self.brush.distance(&p) > SAME {
            out.push(p);
        }
    }
}

/// A place of the path. The state of the pen can change while the pen stays there.
#[derive(Clone, Copy, Debug)]
struct Knot {
    /// The state with the largest pressure during the stay.
    arrive: Node,
    leave: Node,
}

/// A smooth curve through all positions.
#[derive(Clone, Debug)]
struct Path {
    linear: bool,
    build_up: bool,
    before: Option<(f32, f32)>,
    from: Option<Knot>,
    /// The curve to this place is final when the next position is known.
    to: Option<Knot>,
}

impl Path {
    fn push(&mut self, n: Node, out: &mut Vec<(Node, Node)>) {
        let Some(from) = &mut self.from else {
            self.from = Some(Knot { arrive: n, leave: n });
            out.push((n, n));
            return;
        };
        if self.linear {
            out.push((from.leave, n));
            from.leave = n;
            return;
        }
        let Some(to) = &mut self.to else {
            if from.leave.distance(&n) < SAME {
                // No curve waits for the next position, so a stay has an effect at once.
                let stay = n.at(from.leave.x, from.leave.y);
                out.push((from.leave, stay));
                from.leave = stay;
            } else {
                self.to = Some(Knot { arrive: n, leave: n });
            }
            return;
        };
        if to.leave.distance(&n) < SAME {
            let stay = n.at(to.leave.x, to.leave.y);
            to.leave = stay;
            if stay.pressure > to.arrive.pressure {
                to.arrive = Node { time: to.arrive.time, ..stay };
            }
            if self.build_up && stay.time - to.arrive.time > 20.0 {
                self.end(out);
            }
            return;
        }
        let (a, b) = (*from, *to);
        self.curve(&a, &b, Some((n.x, n.y)), out);
        self.before = Some((a.leave.x, a.leave.y));
        self.from = Some(b);
        self.to = Some(Knot { arrive: n, leave: n });
    }

    /// Ends the curve at the last position.
    fn end(&mut self, out: &mut Vec<(Node, Node)>) {
        if let (Some(a), Some(b)) = (self.from, self.to.take()) {
            self.curve(&a, &b, None, out);
            self.before = None;
            self.from = Some(Knot { arrive: b.leave, leave: b.leave });
        }
    }

    /// Writes the curve between two places as straight lines, and the stay at the second place.
    fn curve(&self, a: &Knot, b: &Knot, next: Option<(f32, f32)>, out: &mut Vec<(Node, Node)>) {
        let (s, e) = (a.leave, b.arrive);
        let (p1, p2) = ((s.x, s.y), (e.x, e.y));
        // A curve that starts or ends here goes straight on.
        let p0 = self.before.unwrap_or((2.0 * p1.0 - p2.0, 2.0 * p1.1 - p2.1));
        let p3 = next.unwrap_or((2.0 * p2.0 - p1.0, 2.0 * p2.1 - p1.1));
        // The centripetal form has no loops and no cusps.
        let gap = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1).sqrt();
        let d2 = gap(p1, p2).max(1e-3);
        let fix = |d: f32| if d < 1e-3 { d2 } else { d };
        let (d1, d3) = (fix(gap(p0, p1)), fix(gap(p2, p3)));
        let tangent = |a: f32, b: f32, c: f32, u: f32, v: f32| (b - a) / u - (c - a) / (u + v) + (c - b) / v;
        let m1 = (d2 * tangent(p0.0, p1.0, p2.0, d1, d2), d2 * tangent(p0.1, p1.1, p2.1, d1, d2));
        let m2 = (d2 * tangent(p1.0, p2.0, p3.0, d2, d3), d2 * tangent(p1.1, p2.1, p3.1, d2, d3));
        let c1 = (p1.0 + m1.0 / 3.0, p1.1 + m1.1 / 3.0);
        let c2 = (p2.0 - m2.0 / 3.0, p2.1 - m2.1 / 3.0);
        // Number of lines for an error below 0.05 pixels.
        let bend = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| (a.0 - 2.0 * b.0 + c.0).hypot(a.1 - 2.0 * b.1 + c.1);
        let n = (0.75 * bend(p1, c1, c2).max(bend(c1, c2, p2)) / 0.05).sqrt().ceil().clamp(1.0, 256.0) as usize;
        let mut last = s;
        for i in 1..=n {
            let node = if i == n {
                e
            } else {
                let t = i as f32 / n as f32;
                let r = 1.0 - t;
                let (w0, w1, w2, w3) = (r * r * r, 3.0 * r * r * t, 3.0 * r * t * t, t * t * t);
                s.mix(&e, t).at(w0 * p1.0 + w1 * c1.0 + w2 * c2.0 + w3 * p2.0, w0 * p1.1 + w1 * c1.1 + w2 * c2.1 + w3 * p2.1)
            };
            out.push((last, node));
            last = node;
        }
        if b.leave != b.arrive {
            out.push((b.arrive, b.leave));
        }
    }
}

/// A step of the spacing. The dynamics make one or more dabs from it.
#[derive(Clone, Copy, Debug)]
struct Step {
    node: Node,
    heading: (f32, f32),
    number: u32,
    distance: f32,
}

/// Measures the distance along the path.
#[derive(Clone, Debug, Default)]
struct Walker {
    /// Part of the way to the next step, 0 to 1.
    phase: f32,
    /// Position of a stroke that still has no direction.
    waiting: Option<Node>,
    started: bool,
    heading: Option<(f32, f32)>,
    steps: u32,
    length: f32,
    /// Size and paint of the first dab, for a tap with increasing pressure.
    first: (f32, f32),
}

/// The iterator over the dabs of one stroke.
#[derive(Clone, Debug)]
pub struct Dabs {
    brush: Arc<Brush>,
    options: DabOptions,
    texture: Option<Arc<TextureMap>>,
    raw: Option<PenSample>,
    speed: f32,
    run: f32,
    smoother: Smoother,
    path: Path,
    walker: Walker,
    start_heading: Option<f32>,
    start_twist: Option<f32>,
    count: u32,
    stroke_color: Option<[f32; 3]>,
    bristles: Option<Bristles>,
    erodible: Option<Erodible>,
    last_center: Option<(f32, f32)>,
    out: VecDeque<Dab>,
    finished: bool,
    overflow: bool,
}

impl Dabs {
    pub fn new(brush: Arc<Brush>, options: DabOptions) -> Self {
        let texture = (brush.texture.enabled && brush.texture.each_tip).then(|| TextureMap::new(&brush.texture)).flatten();
        Self {
            smoother: Smoother::new(&brush, options.zoom),
            path: Path { linear: options.linear, build_up: brush.build_up, before: None, from: None, to: None },
            bristles: if let Tip::Bristle(t) = &brush.tip { Some(Bristles::new(*t, options.seed)) } else { None },
            erodible: if let Tip::Erodible(t) = &brush.tip { Some(Erodible::new(*t, options.wear.clone())) } else { None },
            texture: texture.map(Arc::new),
            brush,
            options,
            raw: None,
            speed: 0.0,
            run: 0.0,
            walker: Walker::default(),
            start_heading: None,
            start_twist: None,
            count: 0,
            stroke_color: None,
            last_center: None,
            out: VecDeque::new(),
            finished: false,
            overflow: false,
        }
    }

    pub fn brush(&self) -> &Arc<Brush> {
        &self.brush
    }

    /// The texture that applies to each dab.
    pub fn texture(&self) -> Option<&TextureMap> {
        self.texture.as_deref()
    }

    /// The stroke has more than [`MAX_DABS`] dabs. More samples have no effect.
    pub fn overflow(&self) -> bool {
        self.overflow
    }

    /// The shape of an erodible tip after the last dab.
    pub fn wear(&self) -> Option<Wear> {
        self.erodible.as_ref().map(Erodible::wear)
    }

    /// Adds samples. Samples that hover above the surface have no effect.
    pub fn push(&mut self, samples: &[PenSample]) {
        let (mut nodes, mut pieces) = (Vec::new(), Vec::new());
        for s in samples {
            if self.finished {
                return;
            }
            let Some(s) = s.sanitized().filter(|s| !s.hover) else { continue };
            let node = self.input(&s);
            nodes.clear();
            self.smoother.push(node, &mut nodes);
            for n in &nodes {
                pieces.clear();
                self.path.push(*n, &mut pieces);
                for (a, b) in &pieces {
                    self.walk(a, b);
                }
            }
        }
    }

    /// Ends the stroke. The iterator then returns the last dabs.
    pub fn finish(&mut self) {
        if std::mem::replace(&mut self.finished, true) {
            return;
        }
        let (mut nodes, mut pieces) = (Vec::new(), Vec::new());
        self.smoother.finish(&mut nodes);
        for n in &nodes {
            self.path.push(*n, &mut pieces);
        }
        self.path.end(&mut pieces);
        for (a, b) in &pieces {
            self.walk(a, b);
        }
        if let Some(n) = self.walker.waiting.take() {
            self.first_step(n, (1.0, 0.0));
        }
    }

    /// The dabs that the stroke gets if the pen continues with `next` and then stops. The
    /// state of this iterator does not change. Use it for a preview of the end of the stroke.
    pub fn preview(&self, next: &[PenSample]) -> Vec<Dab> {
        let mut copy = self.clone();
        copy.out.clear();
        copy.push(next);
        // The brush stays behind the pen until the real end of the stroke.
        copy.smoother.end = false;
        if copy.smoother.length > 0.0 && !copy.smoother.moved {
            return Vec::new();
        }
        copy.finish();
        copy.out.into()
    }

    /// Pressure, tilt and speed of a sample after all rules.
    fn input(&mut self, s: &PenSample) -> Node {
        let mut s = *s;
        if let Some(last) = &self.raw {
            // Time never goes back.
            s.time = s.time.max(last.time);
            let d = (s.x - last.x).hypot(s.y - last.y);
            let dt = (s.time - last.time) as f32;
            if dt > 0.0 {
                // A delay of 30 ms removes the noise of the speed.
                self.speed += (d / dt - self.speed) * (1.0 - (-dt / 30.0).exp());
            }
            self.run += d;
        }
        self.raw = Some(s);
        let pose = &self.brush.pose;
        let mut pressure = match s.pressure.filter(|_| s.pointer != PointerType::Mouse) {
            Some(p) => self.options.curve.eval(p),
            None if pose.enabled => pose.pressure / 100.0,
            None => match self.options.mouse {
                MouseRule::Constant => 1.0,
                MouseRule::Velocity => {
                    let zoom = if self.options.zoom.is_finite() { self.options.zoom.clamp(0.01, 64.0) } else { 1.0 };
                    let start = (0.35 + self.run * zoom / 25.0).min(1.0);
                    (0.2 + 0.8 * (-self.speed * zoom / 1.8).exp()) * start
                }
            },
        };
        let mut angles = s.angles();
        let mut twist = s.twist;
        if pose.enabled {
            if pose.override_pressure {
                pressure = pose.pressure / 100.0;
            }
            let own = angles.map(|(az, alt)| super::pen::angles_to_tilt(az, alt));
            let pick = |o: bool, v: f32, device: Option<f32>| device.filter(|_| !o).unwrap_or((v * 0.9).clamp(-89.0, 89.0));
            let (tx, ty) = (pick(pose.override_tilt_x, pose.tilt_x, own.map(|t| t.0)), pick(pose.override_tilt_y, pose.tilt_y, own.map(|t| t.1)));
            angles = Some(super::pen::tilt_to_angles(tx, ty));
            if pose.override_rotation || twist.is_none() {
                twist = Some(pose.rotation);
            }
        }
        let lean = angles.map(|(az, alt)| {
            let ((s, c), l) = (az.to_radians().sin_cos(), alt.to_radians().cos());
            (c * l, s * l)
        });
        Node { x: s.x, y: s.y, pressure, lean, twist, wheel: s.tangential_pressure, time: s.time, speed: self.speed }
    }

    /// The value of a control, 0 to 1. `None` means that the control is off or that the pen
    /// does not report the value.
    fn control(&self, c: Control, fade: u32, n: &Node, step: u32) -> Option<f32> {
        match c {
            Control::Off | Control::InitialDirection | Control::Direction | Control::InitialRotation => None,
            Control::Fade => Some((1.0 - step as f32 / fade.max(1) as f32).max(0.0)),
            Control::PenPressure => Some(n.pressure),
            Control::PenTilt => n.tilt(),
            Control::StylusWheel => n.wheel.map(|w| (w + 1.0) * 0.5),
            Control::Rotation => n.twist.map(|t| t / 360.0),
        }
    }

    /// A dynamic value between the minimum and 1. `random` is `None` for the value without jitter.
    fn value(&self, d: &Dynamic, n: &Node, step: u32, random: Option<f32>) -> f32 {
        let low = d.minimum / 100.0;
        let v = self.control(d.control, d.fade_steps, n, step).map_or(1.0, |c| low + (1.0 - low) * c);
        match random {
            Some(r) => v - (v - low).max(0.0) * d.jitter / 100.0 * r,
            None => v,
        }
    }

    /// The size without random changes, in pixels.
    fn size_at(&self, n: &Node, step: u32) -> f32 {
        let s = &self.brush.shape;
        self.brush.size * if s.enabled { self.value(&s.size, n, step, None) } else { 1.0 }
    }

    /// Paint of a dab without random changes.
    fn paint_at(&self, n: &Node, step: u32) -> f32 {
        let t = &self.brush.transfer;
        if t.enabled { self.value(&t.opacity, n, step, None) * self.value(&t.flow, n, step, None) } else { 1.0 }
    }

    /// Distance to the next step in pixels.
    fn spacing(&self, n: &Node) -> f32 {
        let b = &*self.brush;
        let size = self.size_at(n, self.walker.steps);
        let step = b.spacing / 100.0 * size;
        if self.bristles.is_some() {
            // The bristles draw lines between the steps. Short lines follow a curve well.
            return step.min((0.04 * size).max(1.0)).max(0.25);
        }
        // Length of the tip in the direction of the stroke, relative to the size.
        let (mut wx, mut wy) = (1.0, b.roundness / 100.0);
        if let Tip::Sampled(s) = &b.tip {
            if let Some(i) = s.images.first() {
                let side = i.side() as f32;
                wx *= i.width() as f32 / side;
                wy *= i.height() as f32 / side;
            }
        }
        let mut k = wx.min(1.0);
        if (wx - wy).abs() > 1e-3 {
            let h = self.walker.heading.unwrap_or((1.0, 0.0));
            let angle = self.angle(n, h).to_radians();
            // Direction of the stroke in tip coordinates.
            let (s, c) = angle.sin_cos();
            let (u, v) = (c * h.0 - s * h.1, s * h.0 + c * h.1);
            k = 1.0 / (u / wx).hypot(v / wy.max(0.01));
        }
        (step * k).max(0.2)
    }

    /// The angle of the tip without random changes, in degrees.
    fn angle(&self, n: &Node, heading: (f32, f32)) -> f32 {
        let s = &self.brush.shape;
        let base = self.brush.angle;
        if !s.enabled {
            return base;
        }
        // The document has a y axis that points down, so a clockwise angle is negative.
        let clockwise = match s.angle.control {
            Control::Direction => heading.1.atan2(heading.0).to_degrees(),
            Control::InitialDirection => self.start_heading.unwrap_or(0.0),
            Control::InitialRotation => self.start_twist.unwrap_or(0.0),
            Control::Rotation => n.twist.unwrap_or(0.0),
            Control::PenTilt => match n.lean {
                Some(l) if l.0.hypot(l.1) > 0.03 => l.1.atan2(l.0).to_degrees(),
                _ => 0.0,
            },
            c => self.control(c, s.angle.fade_steps, n, self.walker.steps).map_or(0.0, |v| -360.0 * v),
        };
        base - clockwise
    }

    fn needs_direction(&self) -> bool {
        let s = &self.brush.shape;
        (s.enabled && matches!(s.angle.control, Control::Direction | Control::InitialDirection))
            || matches!(&self.brush.tip, Tip::Sampled(t) if t.ranks.iter().any(|r| r.select == TipSelect::Angular))
    }

    fn first_step(&mut self, n: Node, heading: (f32, f32)) {
        self.walker.started = true;
        self.start_heading = Some(heading.1.atan2(heading.0).to_degrees());
        self.start_twist = n.twist;
        self.walker.first = (self.size_at(&n, 0), self.paint_at(&n, 0));
        self.step(n, heading);
    }

    fn step(&mut self, node: Node, heading: (f32, f32)) {
        let s = Step { node, heading, number: self.walker.steps, distance: self.walker.length };
        self.walker.steps += 1;
        self.emit(&s);
    }

    /// Moves along a straight line and makes the steps on it.
    fn walk(&mut self, a: &Node, b: &Node) {
        let d = a.distance(b);
        if !self.walker.started {
            if !self.needs_direction() {
                self.first_step(*a, self.walker.heading.unwrap_or((1.0, 0.0)));
            } else {
                // Wait until the direction is clear, then start at the first position.
                let mut start = *self.walker.waiting.get_or_insert(*a);
                if b.pressure > start.pressure {
                    start = b.at(start.x, start.y);
                }
                let far = start.distance(b);
                if far < 1.5 {
                    self.walker.waiting = Some(start);
                    return;
                }
                self.walker.waiting = None;
                let h = ((b.x - start.x) / far, (b.y - start.y) / far);
                self.walker.heading = Some(h);
                self.first_step(start, h);
                return self.advance(&start, b, far);
            }
        }
        if d > 0.0 {
            let h = ((b.x - a.x) / d, (b.y - a.y) / d);
            self.walker.heading = Some(match self.walker.heading {
                None => h,
                Some(o) => {
                    // A delay of a few pixels hides the steps of a device with whole numbers.
                    let k = 1.0 - (-d / (0.04 * self.brush.size).clamp(0.5, 6.0)).exp();
                    let (x, y) = (o.0 + (h.0 - o.0) * k, o.1 + (h.1 - o.1) * k);
                    let l = x.hypot(y);
                    if l > 1e-3 { (x / l, y / l) } else { h }
                }
            });
        }
        self.advance(a, b, d);
    }

    fn advance(&mut self, a: &Node, b: &Node, d: f32) {
        let time = if self.brush.build_up { (b.time - a.time).clamp(0.0, 10_000.0) as f32 / 1000.0 * BUILD_UP_RATE } else { 0.0 };
        let heading = self.walker.heading.unwrap_or((1.0, 0.0));
        let start = self.walker.length;
        let mut u = 0.0f32;
        while !self.overflow {
            let here = a.mix(b, u);
            let rate = d / self.spacing(&here) + time;
            let left = rate * (1.0 - u);
            let need = 1.0 - self.walker.phase;
            if left < need {
                self.walker.phase += left;
                break;
            }
            u = (u + need / rate).min(1.0);
            self.walker.phase = 0.0;
            self.walker.length = start + d * u;
            self.step(a.mix(b, u), heading);
        }
        self.walker.length = start + d;
        // A tap starts with a small pressure. The mark must have the size of the full pressure.
        if self.walker.steps == 1 {
            let (size, paint) = (self.size_at(b, 0), self.paint_at(b, 0));
            let first = self.walker.first;
            if size > first.0 * 1.08 + 0.1 || paint > first.1 + 0.04 {
                self.walker.first = (size, paint);
                let s = Step { node: *b, heading, number: 0, distance: self.walker.length };
                self.emit(&s);
            }
        }
    }

    fn emit(&mut self, s: &Step) {
        let brush = self.brush.clone();
        let b = &*brush;
        let n = &s.node;
        let sc = &b.scatter;
        let single = self.bristles.is_some();
        let count = if sc.enabled && !single {
            let r = hash01(self.options.seed, s.number, 7);
            ((sc.count as f32 * self.value(&sc.count_dynamics, n, s.number, Some(r))).round() as u32).clamp(1, 16)
        } else {
            1
        };
        for _ in 0..count {
            if self.count >= MAX_DABS {
                self.overflow = true;
                return;
            }
            if let Some(d) = self.dab(b, s) {
                self.out.push_back(d);
            }
            self.count += 1;
        }
    }

    fn dab(&mut self, b: &Brush, s: &Step) -> Option<Dab> {
        let (n, step, index) = (&s.node, s.number, self.count);
        let seed = self.options.seed;
        let r = |channel: u32| hash01(seed, index, channel);
        let shape = &b.shape;
        let (mut size, mut angle, mut round) = (b.size, b.angle, b.roundness / 100.0);
        let (mut fx, mut fy) = (b.flip_x, b.flip_y);
        if shape.enabled {
            size *= self.value(&shape.size, n, step, Some(r(0)));
            angle = self.angle(n, s.heading) + (r(1) - 0.5) * 3.6 * shape.angle.jitter;
            round = (round * self.value(&shape.roundness, n, step, Some(r(2)))).max(0.01);
            if shape.size.control == Control::PenTilt {
                round *= 1.0 + (shape.tilt_scale / 100.0 - 1.0) * n.tilt().unwrap_or(0.0);
                round = round.max(0.01);
            }
            fx ^= shape.flip_x_jitter && r(3) < 0.5;
            fy ^= shape.flip_y_jitter && r(4) < 0.5;
        }
        if size < 0.05 {
            return None;
        }
        let projection = shape.enabled && shape.projection;
        if projection && shape.angle.control != Control::Rotation {
            angle -= n.twist.unwrap_or(0.0);
        }
        let (sin, cos) = angle.to_radians().sin_cos();
        let (sx, sy) = (size * 0.5 * if fx { -1.0 } else { 1.0 }, size * 0.5 * round * if fy { -1.0 } else { 1.0 });
        let mut m = [cos * sx, sin * sy, -sin * sx, cos * sy];
        if let (true, Some(l)) = (projection, n.lean) {
            let len = l.0.hypot(l.1);
            if len > 1e-3 {
                // A flat nib that leans looks shorter in the direction of the pen.
                let k = (1.0 - len * len).max(0.0).sqrt().max(0.05) - 1.0;
                let (ax, ay) = (l.0 / len, l.1 / len);
                m = mul([1.0 + k * ax * ax, k * ax * ay, k * ax * ay, 1.0 + k * ay * ay], m);
            }
        }
        let (mut x, mut y) = (n.x, n.y);
        let sc = &b.scatter;
        if sc.enabled && sc.amount > 0.0 && self.bristles.is_none() {
            let far = sc.amount / 100.0 * size * self.control(sc.control, sc.fade_steps, n, step).unwrap_or(1.0);
            if sc.both_axes {
                let ((s, c), d) = ((r(5) * std::f32::consts::TAU).sin_cos(), far * r(6).sqrt());
                (x, y) = (x + c * d, y + s * d);
            } else {
                let d = far * (2.0 * r(5) - 1.0);
                (x, y) = (x - s.heading.1 * d, y + s.heading.0 * d);
            }
        }
        let moved = self.last_center.map_or(0.0, |c| (n.x - c.0).hypot(n.y - c.1));
        self.last_center = Some((n.x, n.y));
        let tip = match &b.tip {
            Tip::Round { hardness } => DabTip::Round { hardness: hardness / 100.0 },
            Tip::Sampled(t) => DabTip::Image(t.images.get(self.select_image(t.images.len(), &t.ranks, n, s, index))?.clone()),
            Tip::Bristle(_) => {
                let pose = BristlePose { x, y, size, matrix: m, pressure: n.pressure, lean: n.lean.unwrap_or((0.0, 0.0)) };
                let strands = self.bristles.as_mut()?.step(&pose);
                if strands.is_empty() {
                    return None;
                }
                DabTip::Bristles(strands)
            }
            Tip::Erodible(_) => {
                let l = n.lean.unwrap_or((0.0, 0.0));
                // The direction of the pen in tip coordinates.
                let lean = (cos * l.0 - sin * l.1, sin * l.0 + cos * l.1);
                let c = self.erodible.as_mut()?.step(n.pressure, lean, moved / size)?;
                (x, y) = (x + m[0] * c.u + m[1] * c.v, y + m[2] * c.u + m[3] * c.v);
                m = m.map(|v| v * c.half);
                DabTip::Image(c.image)
            }
        };
        let t = &b.transfer;
        let transfer = |d: &Dynamic, c: u32| if t.enabled { self.value(d, n, step, Some(r(c))) } else { 1.0 };
        let (opacity, flow) = (transfer(&t.opacity, 9), transfer(&t.flow, 10) * b.flow / 100.0);
        if opacity <= 0.0 || flow <= 0.0 {
            return None;
        }
        let depth = b.texture.depth / 100.0 * if b.texture.each_tip { self.value(&b.texture.depth_dynamics, n, step, Some(r(8))) } else { 1.0 };
        let (wetness, mix) = (transfer(&t.wetness, 11), transfer(&t.mix, 12));
        let color = self.color(b, n, step, index);
        Some(Dab {
            index,
            x,
            y,
            size,
            angle,
            roundness: round,
            pressure: n.pressure,
            direction: s.heading.1.atan2(s.heading.0),
            distance: s.distance,
            time: n.time,
            opacity,
            flow,
            wetness,
            mix,
            color,
            depth,
            tip,
            matrix: m,
            aliased: self.options.aliased,
            noise: (b.noise && !self.options.aliased).then(|| seed ^ index.wrapping_mul(0x9E37_79B9)),
        })
    }

    /// The number of the image for a tip with several images.
    fn select_image(&self, images: usize, ranks: &[super::brush::TipRank], n: &Node, s: &Step, index: u32) -> usize {
        if images <= 1 {
            return 0;
        }
        let seed = self.options.seed;
        if ranks.is_empty() {
            return ((hash01(seed, index, 17) * images as f32) as usize).min(images - 1);
        }
        let mut cell = 0usize;
        for (d, rank) in ranks.iter().enumerate() {
            let c = rank.count.max(1);
            let part = |v: f32| ((v.clamp(0.0, 1.0) * c as f32) as u32).min(c - 1);
            let i = match rank.select {
                TipSelect::Random => part(hash01(seed, index, 17 + d as u32)),
                TipSelect::Incremental => index % c,
                TipSelect::Angular => {
                    // The first image is for the direction up, the next images go clockwise.
                    let a = (s.heading.1.atan2(s.heading.0) / std::f32::consts::TAU + 0.25 + 0.5 / c as f32).rem_euclid(1.0);
                    part(a)
                }
                TipSelect::Velocity => part(n.speed / 4.0),
                TipSelect::Pressure => part(n.pressure),
                TipSelect::TiltX => part(n.lean.map_or(0.5, |l| l.0 * 0.5 + 0.5)),
                TipSelect::TiltY => part(n.lean.map_or(0.5, |l| l.1 * 0.5 + 0.5)),
            };
            cell = cell.saturating_mul(c as usize).saturating_add(i as usize);
        }
        cell % images
    }

    fn color(&mut self, b: &Brush, n: &Node, step: u32, index: u32) -> [f32; 3] {
        let c = &b.color;
        if !c.enabled {
            return self.options.color;
        }
        if let (false, Some(color)) = (c.per_tip, self.stroke_color) {
            return color;
        }
        let r = |channel: u32| hash01(self.options.seed, if c.per_tip { index } else { u32::MAX }, channel);
        let (fg, bg) = (self.options.color, self.options.background);
        let t = if c.foreground_background.is_active() { self.value(&c.foreground_background, n, step, Some(r(13))) } else { 1.0 };
        let rgb = [0, 1, 2].map(|i| bg[i] + (fg[i] - bg[i]) * t);
        let [h, s, v] = rgb_to_hsv(rgb);
        let mix = |a: f32, b: f32, j: f32| a + (b - a) * j / 100.0;
        let h = (h + (r(14) - 0.5) * c.hue / 100.0).rem_euclid(1.0);
        let s = mix(s, r(15), c.saturation);
        let v = mix(v, r(16), c.brightness);
        let s = if c.purity < 0.0 { s * (1.0 + c.purity / 100.0) } else { s + (1.0 - s) * c.purity / 100.0 * (s > 0.0) as u8 as f32 };
        let out = hsv_to_rgb([h, s.clamp(0.0, 1.0), v.clamp(0.0, 1.0)]);
        self.stroke_color = Some(out);
        out
    }

    /// The coverage of a dab as pixels inside `clip`, with noise and texture.
    pub fn mask(&self, dab: &Dab, clip: IRect) -> DabMask {
        let Some(stamp) = dab.stamp(&Map::IDENTITY) else { return DabMask::default() };
        let r = stamp.rect.intersect(&clip);
        if r.is_empty() {
            return DabMask::default();
        }
        let mut data = vec![0.0f32; r.w() * r.h()];
        for (y, row) in data.chunks_exact_mut(r.w()).enumerate() {
            for (i, part) in row.chunks_mut(SPAN).enumerate() {
                dab.cover_row(&stamp, self.texture(), r.y0 + y as i32, r.x0 + (i * SPAN) as i32, part);
            }
        }
        DabMask { x: r.x0, y: r.y0, w: r.w(), h: r.h(), data }
    }
}

impl Iterator for Dabs {
    type Item = Dab;

    fn next(&mut self) -> Option<Dab> {
        self.out.pop_front()
    }
}

/// Hue, saturation and value, all from 0 to 1.
pub fn rgb_to_hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let d = hi - lo;
    if d <= 0.0 {
        return [0.0, 0.0, hi];
    }
    let h = if hi == r {
        (g - b) / d
    } else if hi == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [(h / 6.0).rem_euclid(1.0), d / hi, hi]
}

pub fn hsv_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::stylus::brush::*;
    use crate::studio5::stylus::tip::TipImage;

    fn line(n: usize, dx: f32, dy: f32) -> Vec<PenSample> {
        (0..n).map(|i| PenSample::pen(100.0 + dx * i as f32, 100.0 + dy * i as f32, 0.2 + 0.7 * i as f32 / n as f32, 5.0 * i as f64)).collect()
    }

    fn scribble(n: u32) -> Vec<PenSample> {
        (0..n)
            .map(|i| {
                let a = i as f32 * 0.11;
                PenSample {
                    tilt_x: Some(50.0 * a.cos()),
                    tilt_y: Some(30.0 * a.sin()),
                    twist: Some((i as f32 * 7.0) % 360.0),
                    tangential_pressure: Some((a * 0.7).sin()),
                    ..PenSample::pen(
                        300.0 + 150.0 * a.cos() + 3.0 * hash01(5, i, 0),
                        300.0 + 90.0 * (2.0 * a).sin(),
                        0.5 + 0.5 * (a * 0.5).sin(),
                        4.0 * i as f64,
                    )
                }
            })
            .collect()
    }

    fn run(b: &Brush, s: &[PenSample]) -> Vec<Dab> {
        run_with(b, s, DabOptions::default())
    }

    fn run_with(b: &Brush, s: &[PenSample], o: DabOptions) -> Vec<Dab> {
        b.validate().unwrap();
        let mut d = Dabs::new(Arc::new(b.clone()), o);
        d.push(s);
        d.finish();
        d.collect()
    }

    /// A brush that uses each dynamic.
    fn complex() -> Brush {
        let any = |control| Dynamic { control, jitter: 40.0, minimum: 10.0, fade_steps: 30 };
        Brush {
            roundness: 60.0,
            shape: ShapeDynamics {
                enabled: true,
                size: any(Control::PenPressure),
                angle: any(Control::Direction),
                roundness: any(Control::PenTilt),
                flip_x_jitter: true,
                ..ShapeDynamics::default()
            },
            scatter: Scatter {
                enabled: true,
                amount: 80.0,
                both_axes: true,
                count: 3,
                count_dynamics: any(Control::StylusWheel),
                ..Scatter::default()
            },
            transfer: Transfer { enabled: true, opacity: any(Control::PenPressure), flow: any(Control::Fade), ..Transfer::default() },
            color: ColorDynamics { enabled: true, hue: 50.0, saturation: 30.0, brightness: 20.0, ..ColorDynamics::default() },
            smoothing: Smoothing { amount: 20.0, ..Smoothing::default() },
            build_up: true,
            noise: true,
            ..Brush::default()
        }
    }

    /// All values of a dab. The pixels of an image are too long for a text.
    fn key(d: &Dab) -> String {
        let tip = match &d.tip {
            DabTip::Image(i) => {
                format!("{} {} {}", i.width(), i.height(), i.values().iter().fold(0u64, |h, v| h.wrapping_mul(31).wrapping_add(*v as u64)))
            }
            t => format!("{t:?}"),
        };
        format!("{tip} {:?}", Dab { tip: DabTip::Round { hardness: 1.0 }, ..d.clone() })
    }

    #[test]
    fn the_dabs_do_not_depend_on_the_split_into_calls() {
        let samples = scribble(300);
        let string = Brush { smoothing: Smoothing { amount: 30.0, pulled_string: true, ..Smoothing::default() }, ..Brush::default() };
        let bristle = Brush { tip: Tip::Bristle(BristleTip::default()), ..Brush::default() };
        let worn = Brush { tip: Tip::Erodible(ErodibleTip::default()), ..Brush::default() };
        for b in [Brush::default(), complex(), string, bristle, worn] {
            let all: Vec<String> = run(&b, &samples).iter().map(key).collect();
            assert!(all.len() > 50);
            for split in [1usize, 2, 7, 100] {
                let mut d = Dabs::new(Arc::new(b.clone()), DabOptions::default());
                let mut got = Vec::new();
                for part in samples.chunks(split) {
                    d.push(part);
                    // A preview between two calls has no effect on the stroke.
                    let _ = d.preview(&[PenSample::pen(500.0, 500.0, 1.0, 1e6)]);
                    got.extend(d.by_ref().map(|d| key(&d)));
                }
                d.finish();
                got.extend(d.map(|d| key(&d)));
                assert!(got == all, "split {split}: {} and {} dabs", got.len(), all.len());
            }
        }
    }

    #[test]
    fn the_spacing_is_constant_and_follows_the_size() {
        let b = Brush { size: 40.0, spacing: 25.0, ..Brush::default() };
        let d = run(&b, &line(50, 7.0, 3.0));
        for w in d.windows(2) {
            let l = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
            assert!((l - 10.0).abs() < 0.02, "{l}");
        }
        assert_eq!((d[0].x, d[0].y), (100.0, 100.0));
        // A flat tip that moves in the direction of its short side needs more dabs.
        let flat = Brush { roundness: 20.0, ..b.clone() };
        let (across, along) = (run(&flat, &line(50, 0.0, 7.0)), run(&flat, &line(50, 7.0, 0.0)));
        assert!((across[5].y - across[4].y - 2.0).abs() < 0.02 && (along[5].x - along[4].x - 10.0).abs() < 0.02);
        // A larger size gives larger steps.
        let pen = Brush { shape: ShapeDynamics { enabled: true, size: Dynamic::pen(0.0), ..ShapeDynamics::default() }, ..b };
        let d = run(&pen, &line(80, 7.0, 0.0));
        let gap = |i: usize| d[i + 1].x - d[i].x;
        assert!(gap(d.len() - 2) > 2.0 * gap(1));
        for w in d.windows(2).skip(2) {
            assert!((w[1].x - w[0].x - 0.25 * w[0].size).abs() < 0.35, "{} {}", w[1].x - w[0].x, w[0].size);
        }
    }

    #[test]
    fn the_curve_goes_through_the_samples_and_is_round() {
        let s: Vec<PenSample> = (0..=24)
            .map(|i| (i as f32 / 24.0 * std::f32::consts::TAU).sin_cos())
            .map(|(s, c)| PenSample::pen(200.0 + 80.0 * c, 200.0 + 80.0 * s, 1.0, 0.0))
            .collect();
        let b = Brush { size: 4.0, ..Brush::default() };
        let d = run(&b, &s);
        for p in &d {
            let r = (p.x - 200.0).hypot(p.y - 200.0);
            // The first and the last part have only one neighbour.
            let ends = (p.x - 280.0).hypot(p.y - 200.0) < 45.0;
            assert!((r - 80.0).abs() < if ends { 1.0 } else { 0.08 }, "{r} at {} {}", p.x, p.y);
        }
        for q in &s {
            assert!(d.iter().any(|p| (p.x - q.x).hypot(p.y - q.y) < 0.75));
        }
        // Straight lines cut the circle.
        let l = run_with(&b, &s, DabOptions { linear: true, ..DabOptions::default() });
        let low = l.iter().map(|p| (p.x - 200.0).hypot(p.y - 200.0)).fold(f32::MAX, f32::min);
        assert!((low - 80.0 * (std::f32::consts::PI / 24.0).cos()).abs() < 0.05, "{low}");
    }

    #[test]
    fn controls_have_known_values() {
        let with = |shape: ShapeDynamics| Brush { shape: ShapeDynamics { enabled: true, ..shape }, ..Brush::default() };
        let still = |p: PenSample| vec![p];
        let size = |c: Control, p: PenSample| {
            run(&with(ShapeDynamics { size: Dynamic { control: c, minimum: 20.0, ..Dynamic::default() }, ..ShapeDynamics::default() }), &still(p))[0]
                .size
        };
        let p = PenSample { tilt_x: Some(45.0), twist: Some(90.0), tangential_pressure: Some(0.0), ..PenSample::pen(50.0, 50.0, 0.5, 0.0) };
        assert!((size(Control::PenPressure, p) - 30.0 * 0.6).abs() < 1e-3);
        assert!((size(Control::PenTilt, p) - 30.0 * 0.6).abs() < 1e-2);
        assert!((size(Control::Rotation, p) - 30.0 * 0.4).abs() < 1e-3);
        assert!((size(Control::StylusWheel, p) - 30.0 * 0.6).abs() < 1e-3);
        // A device without the value gives the full size.
        assert_eq!(size(Control::PenTilt, PenSample::mouse(5.0, 5.0, 0.0)), 30.0);
        let angle = |c: Control, s: &[PenSample]| {
            run(&with(ShapeDynamics { angle: Dynamic { control: c, ..Dynamic::default() }, ..ShapeDynamics::default() }), s)
                .last()
                .unwrap()
                .angle
                .rem_euclid(360.0)
        };
        assert!((angle(Control::Direction, &line(20, 5.0, 0.0)) - 0.0).abs() < 0.1);
        // Down on the screen is -90 degrees.
        assert!((angle(Control::Direction, &line(20, 0.0, 5.0)) - 270.0).abs() < 0.1);
        assert!((angle(Control::Direction, &line(20, 5.0, -5.0)) - 45.0).abs() < 0.1);
        let mut bent = line(20, 5.0, 0.0);
        bent.extend((1..20).map(|i| PenSample::pen(195.0, 100.0 + 5.0 * i as f32, 1.0, 100.0 + i as f64)));
        assert!((angle(Control::InitialDirection, &bent) - 0.0).abs() < 0.1);
        assert!((angle(Control::Direction, &bent) - 270.0).abs() < 1.0);
        assert!((angle(Control::Rotation, &still(p)) - 270.0).abs() < 1e-3);
        // The pen leans to the right and down: 45 degrees clockwise.
        assert!((angle(Control::PenTilt, &still(PenSample { tilt_x: Some(30.0), tilt_y: Some(30.0), ..p })) - 315.0).abs() < 0.01);
        let fade = with(ShapeDynamics {
            size: Dynamic { control: Control::Fade, fade_steps: 10, minimum: 50.0, ..Dynamic::default() },
            ..ShapeDynamics::default()
        });
        let d = run(&fade, &line(60, 5.0, 0.0));
        assert_eq!((d[0].size, d[5].size, d[10].size, d[15].size), (30.0, 22.5, 15.0, 15.0));
    }

    #[test]
    fn random_values_come_from_the_seed_and_stay_in_their_range() {
        let b = complex();
        let s = scribble(200);
        let a = run(&b, &s);
        assert_eq!(a.iter().map(key).collect::<Vec<_>>(), run(&b, &s).iter().map(key).collect::<Vec<_>>());
        let other = run_with(&b, &s, DabOptions { seed: 2, ..DabOptions::default() });
        assert_ne!(key(&a[5]), key(&other[5]));
        let b = Brush {
            shape: ShapeDynamics { enabled: true, size: Dynamic { jitter: 100.0, minimum: 40.0, ..Dynamic::default() }, ..ShapeDynamics::default() },
            scatter: Scatter { enabled: true, amount: 200.0, count: 4, ..Scatter::default() },
            ..Brush::default()
        };
        let d = run(&b, &line(200, 7.0, 0.0));
        let (lo, hi) = d.iter().fold((f32::MAX, 0.0f32), |(a, b), d| (a.min(d.size), b.max(d.size)));
        assert!((12.0..13.0).contains(&lo) && (29.0..=30.0).contains(&hi), "{lo} {hi}");
        let far = d.iter().map(|d| (d.y - 100.0).abs() / d.size).fold(0.0, f32::max);
        assert!((1.8..=2.0).contains(&far), "{far}");
        assert_eq!(d.iter().filter(|q| q.distance == d[0].distance).count(), 4);
    }

    #[test]
    fn smoothing_removes_noise_and_the_end_reaches_the_pen() {
        let noisy: Vec<PenSample> =
            (0..200).map(|i| PenSample::pen(100.0 + 3.0 * i as f32, 200.0 + 4.0 * (hash01(3, i, 0) - 0.5), 0.8, 5.0 * i as f64)).collect();
        let rough = |s: Smoothing, z: f32| {
            let b = Brush { size: 8.0, smoothing: s, ..Brush::default() };
            let d = run_with(&b, &noisy, DabOptions { zoom: z, ..DabOptions::default() });
            let m = d.iter().map(|d| (d.y - 200.0).powi(2)).sum::<f32>() / d.len() as f32;
            (m.sqrt(), *d.last().map(|d| (d.x, d.y)).as_ref().unwrap())
        };
        let s = Smoothing { amount: 30.0, ..Smoothing::default() };
        let (none, _) = rough(Smoothing::default(), 1.0);
        let (some, end) = rough(s, 1.0);
        assert!(some < none * 0.5, "{none} -> {some}");
        assert!((end.0 - 697.0).abs() < 2.5, "{end:?}");
        let (_, early) = rough(Smoothing { catch_up_end: false, ..s }, 1.0);
        assert!(early.0 < 690.0, "{early:?}");
        // At a large zoom the same amount has less effect in the document.
        assert!(rough(s, 8.0).0 > some * 1.2);
        assert!((rough(Smoothing { adjust_for_zoom: false, ..s }, 8.0).0 - some).abs() < 1e-3);
        let (string, end) = rough(Smoothing { pulled_string: true, ..s }, 1.0);
        assert!(string < none * 0.5 && (end.0 - 697.0).abs() < 2.5, "{string} {end:?}");
    }

    #[test]
    fn a_pulled_string_paints_only_when_it_is_tight() {
        let b = Brush { smoothing: Smoothing { amount: 20.0, pulled_string: true, catch_up_end: false, ..Smoothing::default() }, ..Brush::default() };
        // The string has a length of 30 pixels.
        let mut d = Dabs::new(Arc::new(b.clone()), DabOptions::default());
        d.push(&line(6, 5.0, 0.0));
        assert_eq!(d.by_ref().count(), 0);
        assert!(d.preview(&[]).is_empty());
        d.push(&[PenSample::pen(200.0, 100.0, 1.0, 100.0), PenSample::pen(210.0, 100.0, 1.0, 110.0)]);
        d.finish();
        let last = d.last().unwrap();
        assert!((172.0..=180.01).contains(&last.x), "{}", last.x);
        assert_eq!(run(&b, &line(1, 0.0, 0.0)).len(), 1, "a click paints one dab");
    }

    #[test]
    fn a_pen_that_stops_paints_only_with_build_up_or_catch_up() {
        let mut s = line(20, 5.0, 0.0);
        s.extend((1..=100).map(|i| PenSample::pen(195.0, 100.0, 0.8, 100.0 + 10.0 * i as f64)));
        let still = |b: &Brush| run(b, &s).iter().filter(|d| (d.x - 195.0).abs() < 0.5).count();
        assert!(still(&Brush::default()) <= 1);
        let n = still(&Brush { build_up: true, ..Brush::default() });
        assert!((28..=33).contains(&n), "{n} dabs in one second");
        let slow = |catch_up| {
            let b = Brush { smoothing: Smoothing { amount: 60.0, catch_up, catch_up_end: false, ..Smoothing::default() }, ..Brush::default() };
            run(&b, &s).last().unwrap().x
        };
        assert!(slow(true) > 185.0 && slow(false) < 170.0, "{} {}", slow(true), slow(false));
    }

    #[test]
    fn a_tap_has_the_size_of_the_largest_pressure() {
        let b = Brush { shape: ShapeDynamics { enabled: true, size: Dynamic::pen(0.0), ..ShapeDynamics::default() }, ..Brush::default() };
        let tap: Vec<PenSample> =
            [0.05, 0.3, 0.9, 0.4, 0.0].iter().enumerate().map(|(i, p)| PenSample::pen(50.0, 50.0, *p, 4.0 * i as f64)).collect();
        let d = run(&b, &tap);
        let big = d.iter().map(|d| d.size).fold(0.0, f32::max);
        assert!((big - 27.0).abs() < 1e-3, "{big}");
        assert_eq!(run(&Brush::default(), &tap).len(), 1);
        assert!(run(&b, &[]).is_empty());
        let hover = PenSample { hover: true, ..tap[2] };
        assert!(run(&b, &[hover, hover]).is_empty());
    }

    #[test]
    fn a_mouse_has_full_pressure_or_a_pressure_from_the_speed() {
        let b = Brush { shape: ShapeDynamics { enabled: true, size: Dynamic::pen(0.0), ..ShapeDynamics::default() }, ..Brush::default() };
        let s = |v: f32| {
            (0..60).map(|i| PenSample { pressure: Some(0.5), ..PenSample::mouse(10.0 + v * i as f32, 10.0, 8.0 * i as f64) }).collect::<Vec<_>>()
        };
        assert!(run(&b, &s(4.0)).iter().all(|d| d.size == 30.0));
        let speed = |v: f32| run_with(&b, &s(v), DabOptions { mouse: MouseRule::Velocity, ..DabOptions::default() }).last().unwrap().size;
        assert!(speed(2.0) > speed(16.0) * 1.3 && speed(16.0) > speed(60.0), "{} {} {}", speed(2.0), speed(16.0), speed(60.0));
        // The pressure curve applies to a pen.
        let firm = DabOptions { curve: Arc::new(PressureCurve::preset("firm").unwrap()), ..DabOptions::default() };
        let one = [PenSample::pen(5.0, 5.0, 0.5, 0.0)];
        assert!(run_with(&b, &one, firm)[0].size < run(&b, &one)[0].size);
    }

    #[test]
    fn the_pose_replaces_missing_values() {
        let shape = ShapeDynamics { enabled: true, size: Dynamic { control: Control::PenTilt, ..Dynamic::default() }, ..ShapeDynamics::default() };
        let b = Brush { shape, pose: Pose { enabled: true, tilt_x: 50.0, pressure: 30.0, ..Pose::default() }, ..Brush::default() };
        let d = &run(&b, &[PenSample::mouse(5.0, 5.0, 0.0)])[0];
        assert!((d.size - 15.0).abs() < 0.01 && (d.pressure - 0.3).abs() < 1e-6, "{} {}", d.size, d.pressure);
        let pen = PenSample { tilt_x: Some(0.0), tilt_y: Some(0.0), ..PenSample::pen(5.0, 5.0, 0.9, 0.0) };
        assert!(run(&b, &[pen]).is_empty(), "a vertical pen has the size 0");
        let o = Brush { pose: Pose { override_tilt_x: true, override_pressure: true, ..b.pose }, ..b };
        let d = &run(&o, &[pen])[0];
        assert!((d.size - 15.0).abs() < 0.01 && (d.pressure - 0.3).abs() < 1e-6);
    }

    #[test]
    fn colors_change_for_each_dab_or_once() {
        let o = || DabOptions { color: [0.8, 0.2, 0.2], background: [0.2, 0.2, 0.8], ..DabOptions::default() };
        let b = |c: ColorDynamics| Brush { color: ColorDynamics { enabled: true, ..c }, ..Brush::default() };
        let s = line(60, 7.0, 0.0);
        let hue = |d: &Dab| rgb_to_hsv(d.color)[0];
        let d = run_with(&b(ColorDynamics { hue: 20.0, ..ColorDynamics::default() }), &s, o());
        assert!(d.iter().all(|d| hue(d) <= 0.101 || hue(d) >= 0.899));
        assert!(d.windows(2).any(|w| w[0].color != w[1].color));
        let d = run_with(&b(ColorDynamics { hue: 100.0, per_tip: false, ..ColorDynamics::default() }), &s, o());
        assert!(d.windows(2).all(|w| w[0].color == w[1].color) && d[0].color != [0.8, 0.2, 0.2]);
        let d = run_with(
            &b(ColorDynamics {
                foreground_background: Dynamic { control: Control::Fade, fade_steps: 5, ..Dynamic::default() },
                ..ColorDynamics::default()
            }),
            &s,
            o(),
        );
        assert!((d[0].color[0] - 0.8).abs() < 1e-5 && (d[8].color[2] - 0.8).abs() < 1e-5);
        let d = run_with(&b(ColorDynamics { purity: -100.0, ..ColorDynamics::default() }), &s, o());
        assert!((d[0].color[0] - d[0].color[1]).abs() < 1e-5);
        for i in 0..500 {
            let c = [hash01(1, i, 0), hash01(1, i, 1), hash01(1, i, 2)];
            let back = hsv_to_rgb(rgb_to_hsv(c));
            assert!(c.iter().zip(&back).all(|(a, b)| (a - b).abs() < 1e-4), "{c:?} {back:?}");
        }
    }

    #[test]
    fn a_tip_with_several_images_selects_them_by_rule() {
        let images: Vec<Arc<TipImage>> = (0..4).map(|i| Arc::new(TipImage::new8(2 + i, 2, vec![255; 2 * (2 + i) as usize]).unwrap())).collect();
        let b = |select, count| Brush {
            tip: Tip::Sampled(SampledTip { images: images.clone(), ranks: vec![TipRank { count, select }] }),
            ..Brush::default()
        };
        let used = |b: &Brush, s: &[PenSample]| -> Vec<u32> {
            run(b, s).iter().map(|d| if let DabTip::Image(i) = &d.tip { i.width() - 2 } else { 9 }).collect()
        };
        assert_eq!(used(&b(TipSelect::Incremental, 4), &line(30, 5.0, 0.0))[..6], [0, 1, 2, 3, 0, 1]);
        // Up, right, down, left.
        for (i, (dx, dy)) in [(0.0, -5.0), (5.0, 0.0), (0.0, 5.0), (-5.0, 0.0)].into_iter().enumerate() {
            assert!(used(&b(TipSelect::Angular, 4), &line(30, dx, dy)).iter().all(|u| *u == i as u32));
        }
        let mut all = used(&b(TipSelect::Random, 4), &line(60, 5.0, 0.0));
        all.sort();
        all.dedup();
        assert_eq!(all, [0, 1, 2, 3]);
    }

    #[test]
    fn extreme_input_ends_soon_and_makes_no_invalid_values() {
        let b = Brush { size: 0.1, spacing: 1.0, ..Brush::default() };
        let mut d = Dabs::new(Arc::new(b), DabOptions { linear: true, ..DabOptions::default() });
        d.push(&[PenSample::at(-1e6, -1e6), PenSample::at(1e6, 1e6)]);
        assert!(d.overflow());
        for b in [complex(), Brush { tip: Tip::Bristle(BristleTip::default()), ..Brush::default() }] {
            let s = [
                PenSample::at(f32::NAN, 3.0),
                PenSample::pen(0.0, 0.0, f32::INFINITY, f64::NAN),
                PenSample::pen(1e-30, 0.0, 0.0, -5.0),
                PenSample::pen(900.0, -900.0, 1.0, 1e300),
                PenSample { azimuth: Some(1e30), altitude: Some(-1e30), ..PenSample::at(900.0, 900.0) },
            ];
            for d in run(&b, &s) {
                assert!(d.x.is_finite() && d.y.is_finite() && d.size.is_finite() && d.matrix.iter().all(|m| m.is_finite()));
            }
        }
    }

    #[test]
    fn a_mask_has_the_pixels_of_the_dab() {
        let mut d = Dabs::new(Arc::new(Brush::round(20.0, 100.0)), DabOptions::default());
        d.push(&[PenSample::at(30.0, 30.0)]);
        d.finish();
        let dab = d.next().unwrap();
        let all = IRect::new(0, 0, 100, 100);
        let m = d.mask(&dab, all);
        let sum: f32 = m.data.iter().sum();
        assert!((sum - std::f32::consts::PI * 100.0).abs() < 1.0, "{sum}");
        let half = d.mask(&dab, IRect::new(0, 0, 30, 100));
        assert!((half.data.iter().sum::<f32>() - sum / 2.0).abs() < 0.01);
        assert_eq!(d.mask(&dab, IRect::new(60, 60, 90, 90)), DabMask::default());
    }
}
