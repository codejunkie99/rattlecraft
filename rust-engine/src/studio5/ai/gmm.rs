//! Color models: mixtures of Gaussian distributions with full covariance.

use super::img::{det_sym, dist2, dot, invert_sym, mul_sym, sub};

/// A color with a weight and its own covariance. A pixel has no covariance. A superpixel has the
/// covariance of its pixels.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub color: [f32; 3],
    pub cov: [f32; 6],
    pub weight: f32,
}

impl Sample {
    pub fn pixel(color: [f32; 3]) -> Self {
        Self { color, cov: [0.0; 6], weight: 1.0 }
    }
}

#[derive(Clone, Copy, Debug)]
struct Component {
    mean: [f32; 3],
    /// Inverse covariance.
    inv: [f32; 6],
    /// `ln(det(cov)) / 2 - ln(weight)`.
    base: f32,
}

/// A mixture of up to [`Gmm::COMPONENTS`] Gaussian distributions in Lab color space.
#[derive(Clone, Debug)]
pub struct Gmm {
    parts: Vec<Component>,
}

/// Sums of one group of samples.
#[derive(Clone, Copy, Default)]
struct Sums {
    w: f64,
    m: [f64; 3],
    c: [f64; 6],
}

const PAIRS: [(usize, usize); 6] = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];

impl Sums {
    fn add(&mut self, s: &Sample) {
        let w = s.weight as f64;
        self.w += w;
        for k in 0..3 {
            self.m[k] += w * s.color[k] as f64;
        }
        for (k, (a, b)) in PAIRS.into_iter().enumerate() {
            self.c[k] += w * (s.color[a] as f64 * s.color[b] as f64 + s.cov[k] as f64);
        }
    }

    fn mean(&self) -> [f32; 3] {
        self.m.map(|v| (v / self.w) as f32)
    }

    fn cov(&self) -> [f32; 6] {
        let m = self.m.map(|v| v / self.w);
        std::array::from_fn(|k| (self.c[k] / self.w - m[PAIRS[k].0] * m[PAIRS[k].1]) as f32)
    }
}

impl Gmm {
    pub const COMPONENTS: usize = 5;

    /// The variance that is added to each axis. It is about the size of the rounding error of
    /// 8-bit colors, so that a flat area does not give an infinitely narrow distribution.
    const FLOOR: f32 = 2.0;

    /// Learns a mixture. The start is the division of Orchard and Bouman (1991): the group with
    /// the largest variance is cut in two along its main axis. Then each sample moves to its most
    /// probable component, three times. `None` if the samples have no weight.
    pub fn fit(samples: &[Sample]) -> Option<Gmm> {
        let mut group = vec![0usize; samples.len()];
        let mut sums = vec![Sums::default()];
        samples.iter().for_each(|s| sums[0].add(s));
        if sums[0].w <= 0.0 {
            return None;
        }
        while sums.len() < Self::COMPONENTS {
            let axis: Vec<(f32, [f32; 3])> = sums.iter().map(|s| if s.w > 0.0 { main_axis(&s.cov()) } else { (0.0, [0.0; 3]) }).collect();
            let worst = (0..sums.len()).max_by(|a, b| (axis[*a].0 as f64 * sums[*a].w).total_cmp(&(axis[*b].0 as f64 * sums[*b].w))).unwrap_or(0);
            if axis[worst].0 < 0.5 {
                break;
            }
            let limit = dot(axis[worst].1, sums[worst].mean());
            let new = sums.len();
            let mut parts = [Sums::default(); 2];
            for (g, s) in group.iter_mut().zip(samples) {
                if *g == worst {
                    let high = dot(axis[worst].1, s.color) > limit;
                    if high {
                        *g = new;
                    }
                    parts[high as usize].add(s);
                }
            }
            if parts[0].w <= 0.0 || parts[1].w <= 0.0 {
                break;
            }
            sums[worst] = parts[0];
            sums.push(parts[1]);
        }
        let mut gmm = Self::from_sums(&sums)?;
        for _ in 0..3 {
            gmm = gmm.refit(samples)?;
        }
        Some(gmm)
    }

    /// Learns the parameters again: each sample belongs to its most probable component.
    pub fn refit(&self, samples: &[Sample]) -> Option<Gmm> {
        let mut sums = vec![Sums::default(); self.parts.len()];
        for s in samples {
            sums[self.component(s.color)].add(s);
        }
        Self::from_sums(&sums)
    }

    fn from_sums(sums: &[Sums]) -> Option<Gmm> {
        let total: f64 = sums.iter().map(|s| s.w).sum();
        let parts: Vec<Component> = sums
            .iter()
            .filter(|s| s.w > total * 1e-4)
            .map(|s| {
                let mut c = s.cov();
                for k in [0, 3, 5] {
                    c[k] = c[k].max(0.0) + Self::FLOOR;
                }
                Component { mean: s.mean(), inv: invert_sym(&c), base: (0.5 * det_sym(&c).max(1e-12).ln() - (s.w / total).ln()) as f32 }
            })
            .collect();
        (!parts.is_empty()).then_some(Gmm { parts })
    }

    fn component(&self, c: [f32; 3]) -> usize {
        let mut best = (f32::INFINITY, 0);
        for (i, p) in self.parts.iter().enumerate() {
            let e = p.energy(c);
            if e < best.0 {
                best = (e, i);
            }
        }
        best.1
    }

    /// The negative logarithm of the probability of a color, without the constant term. The value
    /// is the one of the most probable component, as in GrabCut.
    pub fn energy(&self, c: [f32; 3]) -> f32 {
        self.parts.iter().map(|p| p.energy(c)).fold(f32::INFINITY, f32::min)
    }

    /// The mean energy of the pixels of a sample.
    pub fn sample_energy(&self, s: &Sample) -> f32 {
        self.parts
            .iter()
            .map(|p| {
                let spread = p.inv[0] * s.cov[0]
                    + p.inv[3] * s.cov[3]
                    + p.inv[5] * s.cov[5]
                    + 2.0 * (p.inv[1] * s.cov[1] + p.inv[2] * s.cov[2] + p.inv[4] * s.cov[4]);
                p.energy(s.color) + 0.5 * spread.max(0.0)
            })
            .fold(f32::INFINITY, f32::min)
    }

    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The smallest distance between a color and the center of a component.
    pub fn nearest_center(&self, c: [f32; 3]) -> f32 {
        self.parts.iter().map(|p| dist2(p.mean, c)).fold(f32::INFINITY, f32::min).sqrt()
    }
}

impl Component {
    fn energy(&self, c: [f32; 3]) -> f32 {
        let d = sub(c, self.mean);
        self.base + 0.5 * dot(d, mul_sym(&self.inv, d))
    }
}

/// The largest eigenvalue of a covariance matrix and its direction (power iteration).
fn main_axis(c: &[f32; 6]) -> (f32, [f32; 3]) {
    // Start with the row that has the largest diagonal value.
    let mut v = if c[0] >= c[3] && c[0] >= c[5] {
        [c[0], c[1], c[2]]
    } else if c[3] >= c[5] {
        [c[1], c[3], c[4]]
    } else {
        [c[2], c[4], c[5]]
    };
    let mut len = 0.0;
    for _ in 0..24 {
        len = dot(v, v).sqrt();
        if len < 1e-12 {
            return (0.0, [1.0, 0.0, 0.0]);
        }
        v = mul_sym(c, v.map(|x| x / len));
        len = dot(v, v).sqrt();
    }
    let n = len.max(1e-12);
    (len, v.map(|x| x / n))
}

#[cfg(test)]
mod tests {
    use super::super::img::Rng;
    use super::*;

    fn cloud(rng: &mut Rng, mean: [f32; 3], sd: [f32; 3], n: usize) -> Vec<Sample> {
        (0..n).map(|_| Sample::pixel(std::array::from_fn(|k| mean[k] + sd[k] * rng.normal()))).collect()
    }

    #[test]
    fn a_mixture_separates_two_color_groups() {
        let mut rng = Rng(2);
        let mut a = cloud(&mut rng, [30.0, 10.0, 10.0], [3.0, 2.0, 1.0], 800);
        a.extend(cloud(&mut rng, [80.0, -20.0, 40.0], [2.0, 5.0, 2.0], 400));
        let b = cloud(&mut rng, [55.0, 0.0, 0.0], [4.0, 4.0, 4.0], 900);
        let (ga, gb) = (Gmm::fit(&a).unwrap(), Gmm::fit(&b).unwrap());
        assert_eq!(ga.len(), 5);
        let right = a.iter().filter(|s| ga.energy(s.color) < gb.energy(s.color)).count()
            + b.iter().filter(|s| gb.energy(s.color) < ga.energy(s.color)).count();
        assert!(right as f32 / 2100.0 > 0.99, "{right}");
        assert!(ga.nearest_center([80.0, -20.0, 40.0]) < 4.0);
    }

    #[test]
    fn a_group_sample_has_the_mean_energy_of_its_pixels() {
        let mut rng = Rng(9);
        let g = Gmm::fit(&cloud(&mut rng, [50.0, 0.0, 0.0], [5.0, 5.0, 5.0], 2000)).unwrap();
        let px = cloud(&mut rng, [60.0, 3.0, 0.0], [1.0, 0.5, 0.5], 500);
        let mut s = Sums::default();
        px.iter().for_each(|p| s.add(p));
        let whole = Sample { color: s.mean(), cov: s.cov(), weight: 500.0 };
        let mean = px.iter().map(|p| g.energy(p.color)).sum::<f32>() / 500.0;
        assert!((g.sample_energy(&whole) - mean).abs() < 0.25, "{} {mean}", g.sample_energy(&whole));
    }

    #[test]
    fn flat_and_empty_samples() {
        let g = Gmm::fit(&vec![Sample::pixel([20.0, 0.0, 0.0]); 10]).unwrap();
        assert_eq!(g.len(), 1);
        assert!(g.energy([20.0, 0.0, 0.0]) < g.energy([25.0, 0.0, 0.0]));
        assert!(Gmm::fit(&[]).is_none());
        assert!(Gmm::fit(&[Sample { weight: 0.0, ..Sample::pixel([1.0; 3]) }]).is_none());
    }
}
