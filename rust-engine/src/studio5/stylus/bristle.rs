//! A tip with separate bristles.
//!
//! Each bristle has a place in the brush and a length. The pressure pushes the brush down, so
//! that more bristles touch the paper and the bristles spread. The end of a bristle follows
//! its place with a delay that depends on the length and the stiffness. The line of each
//! bristle between two dabs is a [`Strand`].

use std::sync::Arc;

use super::brush::{BristleShape, BristleTip};
use super::stamp::Strand;
use super::util::hash01;

#[derive(Clone, Copy, Debug)]
struct Bristle {
    /// Place in the brush: the radius of the brush is 1.
    u: f32,
    v: f32,
    /// Distance of the end from the paper when the brush touches it.
    gap: f32,
    alpha: f32,
    lag: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct End {
    x: f32,
    y: f32,
    touches: bool,
}

/// The state of all bristles during a stroke.
#[derive(Clone, Debug)]
pub struct Bristles {
    tip: BristleTip,
    set: Arc<Vec<Bristle>>,
    ends: Vec<End>,
    last: Option<(f32, f32)>,
}

/// The pose of the brush for one step.
#[derive(Clone, Copy, Debug)]
pub struct BristlePose {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    /// Maps the unit circle to pixels, relative to `x` and `y`.
    pub matrix: [f32; 4],
    pub pressure: f32,
    /// Horizontal part of the direction of the pen, with a length from 0 to 1.
    pub lean: (f32, f32),
}

impl Bristles {
    pub fn new(tip: BristleTip, seed: u32) -> Self {
        let n = (12.0 + 1.8 * tip.bristles).round() as u32;
        let set: Vec<Bristle> = (0..n)
            .map(|i| {
                let r = |c: u32| hash01(seed ^ 0x5bd1_e995, i, c);
                let (u, v) = match tip.shape {
                    BristleShape::RoundPoint | BristleShape::RoundBlunt | BristleShape::RoundCurve | BristleShape::RoundAngle => {
                        // Sunflower spiral: the same density in the complete circle.
                        let (radius, angle) = (((i as f32 + 0.5) / n as f32).sqrt(), i as f32 * 2.399_963_2 + 0.5 * r(0));
                        (radius * angle.cos(), radius * angle.sin())
                    }
                    BristleShape::RoundFan | BristleShape::FlatFan => {
                        let u = 2.0 * (i as f32 + r(0)) / n as f32 - 1.0;
                        let depth = if tip.shape == BristleShape::RoundFan { 0.3 } else { 0.12 };
                        (u, (1.0 - u * u).sqrt() * 0.35 - 0.2 + depth * (r(1) - 0.5))
                    }
                    _ => (2.0 * (i as f32 + r(0)) / n as f32 - 1.0, 0.5 * (van_der_corput(i) - 0.5)),
                };
                let d2 = u * u + v * v;
                let gap = match tip.shape {
                    BristleShape::RoundPoint | BristleShape::FlatPoint => 0.55 * d2,
                    BristleShape::RoundCurve | BristleShape::FlatCurve => 0.28 * d2,
                    BristleShape::RoundAngle | BristleShape::FlatAngle => 0.22 * (u + 1.0),
                    _ => 0.0,
                };
                Bristle { u, v, gap: gap + 0.06 * r(2), alpha: 0.55 + 0.45 * r(3), lag: 0.6 + 0.8 * r(4) }
            })
            .collect();
        Self { tip, ends: vec![End::default(); set.len()], set: Arc::new(set), last: None }
    }

    /// Moves the brush and returns the lines of the bristles that touch the paper.
    pub fn step(&mut self, p: &BristlePose) -> Arc<Vec<Strand>> {
        let moved = self.last.map_or(0.0, |l| (p.x - l.0).hypot(p.y - l.1));
        self.last = Some((p.x, p.y));
        let stiff = self.tip.stiffness / 100.0;
        let length = self.tip.length / 100.0;
        let soft = (1.0 - stiff) * length.sqrt();
        let spread = 1.0 + 0.45 * p.pressure * soft.min(1.5);
        let depth = 0.05 + 0.75 * p.pressure;
        let lag = (p.size * 0.35 * soft * (0.3 + 0.7 * p.pressure)).max(1e-3);
        let radius = p.size * 0.45 / (self.set.len() as f32).sqrt() * self.tip.thickness / 100.0;
        let [a, b, c, d] = p.matrix;
        let mut out = Vec::with_capacity(self.set.len());
        for (s, e) in self.set.iter().zip(&mut self.ends) {
            let (ox, oy) = ((a * s.u + b * s.v) * spread, (c * s.u + d * s.v) * spread);
            let (ax, ay) = (p.x + ox, p.y + oy);
            // A pen that leans to one side presses the bristles of that side more.
            let side = 2.0 * (ox * p.lean.0 + oy * p.lean.1) / p.size.max(1e-3);
            let contact = ((depth + 0.35 * side - s.gap) / 0.12).clamp(0.0, 1.0);
            if contact <= 0.0 {
                *e = End { x: ax, y: ay, touches: false };
                continue;
            }
            let from = if e.touches { *e } else { End { x: ax, y: ay, touches: true } };
            let k = 1.0 - (-moved / (lag * s.lag)).exp();
            let (x, y) = (from.x + (ax - from.x) * k, from.y + (ay - from.y) * k);
            *e = End { x, y, touches: true };
            out.push(Strand { x0: from.x, y0: from.y, x1: x, y1: y, radius: (radius * contact.sqrt()).max(0.2), alpha: s.alpha * contact.sqrt() });
        }
        Arc::new(out)
    }
}

fn van_der_corput(i: u32) -> f32 {
    (i.reverse_bits() >> 8) as f32 / (1u32 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(x: f32, pressure: f32) -> BristlePose {
        BristlePose { x, y: 50.0, size: 40.0, matrix: [20.0, 0.0, 0.0, 20.0], pressure, lean: (0.0, 0.0) }
    }

    #[test]
    fn more_pressure_gives_more_and_wider_contact() {
        for shape in [BristleShape::RoundPoint, BristleShape::RoundCurve, BristleShape::FlatPoint, BristleShape::RoundAngle, BristleShape::FlatFan] {
            let tip = BristleTip { shape, ..BristleTip::default() };
            let count = |p: f32| Bristles::new(tip, 1).step(&pose(50.0, p)).len();
            assert!(count(0.05) < count(1.0) || shape == BristleShape::FlatFan, "{shape:?}");
            let width = |p: f32| {
                let s = Bristles::new(tip, 1).step(&pose(50.0, p));
                s.iter().map(|s| (s.x1 - 50.0).abs()).fold(0.0, f32::max)
            };
            assert!(width(1.0) > width(0.1), "{shape:?}");
        }
    }

    #[test]
    fn the_ends_follow_the_brush_and_the_lines_are_continuous() {
        let mut b = Bristles::new(BristleTip { stiffness: 20.0, ..BristleTip::default() }, 7);
        let mut last: Option<Arc<Vec<Strand>>> = None;
        for i in 0..80 {
            let s = b.step(&pose(50.0 + 2.0 * i as f32, 0.8));
            if let Some(l) = &last {
                for (p, q) in l.iter().zip(s.iter()) {
                    assert_eq!((p.x1, p.y1), (q.x0, q.y0));
                }
            }
            last = Some(s);
        }
        let s = last.unwrap();
        let mean = s.iter().map(|s| s.x1).sum::<f32>() / s.len() as f32;
        // The brush is at 208. The soft bristles are behind it.
        assert!(mean < 206.0 && mean > 190.0, "{mean}");
        let mut stiff = Bristles::new(BristleTip { stiffness: 100.0, ..BristleTip::default() }, 7);
        let s = (0..80).map(|i| stiff.step(&pose(50.0 + 2.0 * i as f32, 0.8))).last().unwrap();
        let mean = s.iter().map(|s| s.x1).sum::<f32>() / s.len() as f32;
        assert!((mean - 208.0).abs() < 1.5, "{mean}");
    }
}
