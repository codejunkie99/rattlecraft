//! A solid tip that becomes blunt, for example a pencil or a chalk.
//!
//! The tip is a height map: the distance of the material from the paper when the pen is
//! vertical. The pressure pushes the tip into the paper, and the tilt of the pen turns the
//! plane of the paper. The material that touches the paper wears away.

use std::sync::Arc;

use super::brush::{ErodibleShape, ErodibleTip};
use super::tip::TipImage;

/// Values in one row of the height map.
pub const GRID: usize = 96;
const NONE: f32 = 1.0e3;
/// Pixels in one row of the contact image.
const CONTACT: usize = 40;

/// The height map of a tip that the artist uses. It stays after the stroke.
#[derive(Clone, Debug, PartialEq)]
pub struct Wear(pub Arc<Vec<f32>>);

#[derive(Clone, Debug)]
pub struct Erodible {
    tip: ErodibleTip,
    height: Arc<Vec<f32>>,
    cache: Option<(Key, Contact)>,
    /// Wear after the image in the cache.
    change: f32,
}

/// Inputs of a contact image in small steps, so that similar dabs use one image.
type Key = (i32, i32, i32);

/// The part of the tip that touches the paper. The image is a square.
#[derive(Clone, Debug)]
pub struct Contact {
    pub image: Arc<TipImage>,
    /// Centre and half side of the square in tip coordinates.
    pub u: f32,
    pub v: f32,
    pub half: f32,
}

fn cell(i: usize) -> f32 {
    2.0 * i as f32 / (GRID - 1) as f32 - 1.0
}

impl Wear {
    /// A new tip.
    pub fn fresh(shape: ErodibleShape) -> Self {
        let mut h = Vec::with_capacity(GRID * GRID);
        for j in 0..GRID {
            for i in 0..GRID {
                let (u, v) = (cell(i), cell(j));
                let r = u.hypot(v);
                h.push(match shape {
                    ErodibleShape::Point if r <= 1.0 => 1.7 * r,
                    ErodibleShape::Flat if r <= 0.97 => 0.0,
                    ErodibleShape::Round if r < 1.0 => 1.0 - (1.0 - r * r).sqrt(),
                    ErodibleShape::Square if u.abs() <= 0.8 && v.abs() <= 0.8 => 0.0,
                    // An equal-sided triangle with a corner at the top.
                    ErodibleShape::Triangle if v <= 0.5 && v >= -1.0 && u.abs() * 1.732 <= v + 1.0 => 0.0,
                    _ => NONE,
                });
            }
        }
        Self(Arc::new(h))
    }

    /// The part of the material that is gone, 0 for a new tip.
    pub fn amount(&self, shape: ErodibleShape) -> f32 {
        let fresh = Self::fresh(shape);
        let (mut sum, mut n) = (0.0, 0.0f32);
        for (a, b) in self.0.iter().zip(fresh.0.iter()) {
            if *b < NONE {
                sum += (a - b).clamp(0.0, 1.0);
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    }
}

impl Erodible {
    pub fn new(tip: ErodibleTip, wear: Option<Wear>) -> Self {
        let height = wear.filter(|w| w.0.len() == GRID * GRID).unwrap_or_else(|| Wear::fresh(tip.shape)).0;
        Self { tip, height, cache: None, change: 0.0 }
    }

    pub fn wear(&self) -> Wear {
        Wear(self.height.clone())
    }

    /// The contact with the paper. `lean` is the horizontal part of the pen direction in tip
    /// coordinates. `moved` is the distance from the previous dab, relative to the size.
    pub fn step(&mut self, pressure: f32, lean: (f32, f32), moved: f32) -> Option<Contact> {
        let l = lean.0.hypot(lean.1).min(0.97);
        // Slope of the paper in tip coordinates.
        let slope = l / (1.0 - l * l).sqrt();
        let k = if l > 1e-3 { slope / l } else { 0.0 };
        let (sx, sy) = (lean.0 * k, lean.1 * k);
        let depth = 0.03 + 0.09 * pressure.clamp(0.0, 1.0);
        let mut low = f32::MAX;
        for (j, row) in self.height.chunks_exact(GRID).enumerate() {
            let base = sy * cell(j);
            for (i, h) in row.iter().enumerate() {
                low = low.min(h - sx * cell(i) - base);
            }
        }
        if low >= NONE * 0.5 {
            return None;
        }
        let key = ((pressure * 64.0).round() as i32, (sx * 48.0).round() as i32, (sy * 48.0).round() as i32);
        let contact = match &self.cache {
            Some((k, c)) if *k == key && self.change < 0.002 => c.clone(),
            _ => {
                let c = self.contact(low, depth, (sx, sy))?;
                self.cache = Some((key, c.clone()));
                self.change = 0.0;
                c
            }
        };
        let softness = self.tip.softness / 100.0;
        if softness > 0.0 && moved > 0.0 {
            // The wear is proportional to the contact pressure and to the distance.
            let rate = 0.012 * softness * softness * moved.min(2.0) * (0.4 + pressure);
            self.change += rate;
            let height = Arc::make_mut(&mut self.height);
            for (j, row) in height.chunks_exact_mut(GRID).enumerate() {
                let base = sy * cell(j);
                for (i, h) in row.iter_mut().enumerate() {
                    let press = depth - (*h - sx * cell(i) - base - low);
                    if press > 0.0 {
                        *h += rate * press / depth;
                    }
                }
            }
        }
        Some(contact)
    }

    fn contact(&self, low: f32, depth: f32, slope: (f32, f32)) -> Option<Contact> {
        let (mut x0, mut y0, mut x1, mut y1) = (GRID, GRID, 0usize, 0usize);
        for (j, row) in self.height.chunks_exact(GRID).enumerate() {
            for (i, h) in row.iter().enumerate() {
                if h - slope.0 * cell(i) - slope.1 * cell(j) - low < depth {
                    (x0, y0, x1, y1) = (x0.min(i), y0.min(j), x1.max(i), y1.max(j));
                }
            }
        }
        if x0 > x1 {
            return None;
        }
        // One cell more on each side for the interpolation.
        let step = 2.0 / (GRID - 1) as f32;
        let (u, v) = ((cell(x0) + cell(x1)) * 0.5, (cell(y0) + cell(y1)) * 0.5);
        let half = ((x1 - x0).max(y1 - y0) as f32 * 0.5 + 1.0) * step;
        let image = TipImage::from_fn(CONTACT as u32, CONTACT as u32, |x, y| {
            let (p, q) = (u + half * (2.0 * x / CONTACT as f32 - 1.0), v + half * (2.0 * y / CONTACT as f32 - 1.0));
            let (gx, gy) = ((p + 1.0) / step, (q + 1.0) / step);
            if gx < 0.0 || gy < 0.0 {
                return 0.0;
            }
            let (i, j) = (gx as usize, gy as usize);
            if i + 1 >= GRID || j + 1 >= GRID {
                return 0.0;
            }
            let (fx, fy) = (gx - i as f32, gy - j as f32);
            let press = |i: usize, j: usize| ((depth - (self.height[j * GRID + i] - slope.0 * cell(i) - slope.1 * cell(j) - low)) / depth).max(-0.5);
            let top = press(i, j) * (1.0 - fx) + press(i + 1, j) * fx;
            let bottom = press(i, j + 1) * (1.0 - fx) + press(i + 1, j + 1) * fx;
            // The contact is almost complete soon after the edge.
            (2.5 * (top * (1.0 - fy) + bottom * fy)).clamp(0.0, 1.0)
        });
        Some(Contact { image: Arc::new(image), u, v, half })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(c: &Contact) -> f32 {
        c.image.mean() * 4.0 * c.half * c.half
    }

    #[test]
    fn a_sharp_point_becomes_blunt_and_a_hard_one_does_not() {
        let mut soft = Erodible::new(ErodibleTip { softness: 80.0, ..ErodibleTip::default() }, None);
        let mut hard = Erodible::new(ErodibleTip { softness: 0.0, ..ErodibleTip::default() }, None);
        let (first, hard_first) = (area(&soft.step(0.5, (0.0, 0.0), 0.0).unwrap()), area(&hard.step(0.5, (0.0, 0.0), 0.0).unwrap()));
        for _ in 0..2000 {
            soft.step(0.5, (0.0, 0.0), 0.1);
            hard.step(0.5, (0.0, 0.0), 0.1);
        }
        let (last, hard_last) = (area(&soft.step(0.5, (0.0, 0.0), 0.0).unwrap()), area(&hard.step(0.5, (0.0, 0.0), 0.0).unwrap()));
        assert!(first < 0.02 && last > first * 2.0, "{first} -> {last}");
        assert!((hard_first - hard_last).abs() < 1e-6);
        assert!(soft.wear().amount(ErodibleShape::Point) > 0.0 && hard.wear().amount(ErodibleShape::Point) == 0.0);
        // The wear stays for the next stroke.
        let mut next = Erodible::new(ErodibleTip { softness: 80.0, ..ErodibleTip::default() }, Some(soft.wear()));
        assert!((area(&next.step(0.5, (0.0, 0.0), 0.0).unwrap()) - last).abs() < 0.2 * last);
    }

    #[test]
    fn pressure_and_tilt_change_the_contact() {
        for shape in [ErodibleShape::Point, ErodibleShape::Round] {
            let mut e = Erodible::new(ErodibleTip { shape, softness: 0.0 }, None);
            let light = area(&e.step(0.1, (0.0, 0.0), 0.0).unwrap());
            let firm = area(&e.step(1.0, (0.0, 0.0), 0.0).unwrap());
            assert!(firm > light * 1.5, "{shape:?}: {light} {firm}");
            // The point of contact moves to the side to which the pen leans.
            let c = e.step(0.5, (0.85, 0.0), 0.0).unwrap();
            assert!(c.u > 0.2 && c.v.abs() < 0.05, "{shape:?}: {} {}", c.u, c.v);
        }
        // A flat tip that leans touches the paper only with its edge.
        let mut e = Erodible::new(ErodibleTip { shape: ErodibleShape::Flat, softness: 0.0 }, None);
        let full = area(&e.step(0.5, (0.0, 0.0), 0.0).unwrap());
        assert!((full - 3.0).abs() < 0.4, "{full}");
        assert!(area(&e.step(0.5, (0.0, 0.7), 0.0).unwrap()) < 0.3 * full);
    }
}
