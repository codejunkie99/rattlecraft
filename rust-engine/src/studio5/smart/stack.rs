//! Stack modes: statistics over the layers of a smart object, for example to remove noise or
//! moving people from a series of photographs.

use rayon::prelude::*;

use super::nested;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackMode {
    Entropy,
    Kurtosis,
    Maximum,
    Mean,
    Median,
    Minimum,
    Range,
    Skewness,
    StandardDeviation,
    Summation,
    Variance,
}

/// `none` is the first name, for commands that switch the mode off.
pub const NAMES: &[&str] = &[
    "none",
    "entropy",
    "kurtosis",
    "maximum",
    "mean",
    "median",
    "minimum",
    "range",
    "skewness",
    "standardDeviation",
    "summation",
    "variance",
];

impl StackMode {
    const ALL: [StackMode; 11] = [
        StackMode::Entropy,
        StackMode::Kurtosis,
        StackMode::Maximum,
        StackMode::Mean,
        StackMode::Median,
        StackMode::Minimum,
        StackMode::Range,
        StackMode::Skewness,
        StackMode::StandardDeviation,
        StackMode::Summation,
        StackMode::Variance,
    ];

    pub fn name(self) -> &'static str {
        NAMES[self as usize + 1]
    }

    /// `Ok(None)` is the name `none`.
    pub fn from_name(s: &str) -> Result<Option<Self>, String> {
        match NAMES.iter().position(|n| n.eq_ignore_ascii_case(s)) {
            Some(0) => Ok(None),
            Some(i) => Ok(Some(Self::ALL[i - 1])),
            None => Err(format!("`mode` must be one of: {}", NAMES.join(", "))),
        }
    }

    /// The statistic of the values 0..=255 as a value from 0 to 255.
    ///
    /// Values without a fixed range get a scale: entropy uses 8 bits as white, the kurtosis
    /// of a normal distribution (3) is middle gray, and a skewness of 0 is middle gray.
    fn value(self, v: &mut [u8]) -> f64 {
        let n = v.len() as f64;
        if v.is_empty() {
            return 0.0;
        }
        let sum = v.iter().map(|x| *x as f64).sum::<f64>();
        let mean = sum / n;
        let moment = |k: i32| v.iter().map(|x| (*x as f64 - mean).powi(k)).sum::<f64>();
        // The sample variance. One layer has no variance.
        let variance = if v.len() > 1 { moment(2) / (n - 1.0) } else { 0.0 };
        let deviation = variance.sqrt();
        match self {
            StackMode::Mean => mean,
            StackMode::Summation => sum,
            StackMode::Maximum => v.iter().copied().max().unwrap_or(0) as f64,
            StackMode::Minimum => v.iter().copied().min().unwrap_or(0) as f64,
            StackMode::Range => (v.iter().copied().max().unwrap_or(0) - v.iter().copied().min().unwrap_or(0)) as f64,
            StackMode::Median => {
                v.sort_unstable();
                let m = v.len() / 2;
                if v.len() % 2 == 1 { v[m] as f64 } else { (v[m - 1] as f64 + v[m] as f64) / 2.0 }
            }
            StackMode::Variance => variance / 255.0,
            StackMode::StandardDeviation => deviation,
            StackMode::Skewness if deviation == 0.0 => 127.5,
            StackMode::Skewness => 127.5 + 42.5 * moment(3) / ((n - 1.0) * deviation.powi(3)),
            StackMode::Kurtosis if deviation == 0.0 => 0.0,
            StackMode::Kurtosis => 42.5 * moment(4) / ((n - 1.0) * deviation.powi(4)),
            StackMode::Entropy => {
                v.sort_unstable();
                let bits: f64 = v.chunk_by(|a, b| a == b).map(|g| g.len() as f64 / n).map(|p| -p * p.log2()).sum();
                bits * 255.0 / 8.0
            }
        }
    }
}

/// Combines the visible layers on the top level of a document. A transparent pixel of a layer
/// does not count.
pub fn combine(doc: &StudioSession, mode: StackMode) -> Result<Surface, String> {
    let mut images = Vec::new();
    for l in doc.doc.layers.iter().filter(|l| l.parent_id == 0 && l.flags.visible && l.kind != LayerKind::Adjustment) {
        let ids = nested::with_children(&doc.doc, &std::collections::HashSet::from([l.id]));
        let mut one = nested::copy_document(doc);
        one.doc.layers.retain(|l| ids.contains(&l.id));
        for x in one.doc.layers.iter_mut().filter(|x| x.id == l.id) {
            x.flags.clipped = false;
        }
        images.push(nested::flatten(&one));
    }
    if images.is_empty() {
        return Err("A stack mode needs a smart object with visible layers".into());
    }
    let mut out = Surface::blank(doc.doc.w, doc.doc.h);
    let row = out.w as usize * 4;
    out.data.par_chunks_mut(row).enumerate().for_each(|(y, line)| {
        let mut values = [Vec::new(), Vec::new(), Vec::new()];
        for (x, px) in line.chunks_exact_mut(4).enumerate() {
            let at = y * row + x * 4;
            values.iter_mut().for_each(Vec::clear);
            let mut alpha = 0;
            for p in images.iter().filter_map(|s| s.data.get(at..at + 4)).filter(|p| p[3] > 0) {
                alpha = alpha.max(p[3]);
                for (v, c) in values.iter_mut().zip(p) {
                    v.push(*c);
                }
            }
            if alpha > 0 {
                for (o, v) in px.iter_mut().zip(&mut values) {
                    *o = (mode.value(v).clamp(0.0, 255.0) + 0.5) as u8;
                }
                px[3] = alpha;
            }
        }
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statistics_have_the_known_values() {
        let v = [10u8, 20, 20, 30, 120];
        let get = |m: StackMode| m.value(&mut v.to_vec());
        assert_eq!(get(StackMode::Mean), 40.0);
        assert_eq!(get(StackMode::Median), 20.0);
        assert_eq!(get(StackMode::Minimum), 10.0);
        assert_eq!(get(StackMode::Maximum), 120.0);
        assert_eq!(get(StackMode::Range), 110.0);
        assert_eq!(get(StackMode::Summation), 200.0);
        // Squares: 900 + 400 + 400 + 100 + 6400 = 8200; 8200 / 4 = 2050.
        assert!((get(StackMode::Variance) * 255.0 - 2050.0).abs() < 1.0e-9);
        assert!((get(StackMode::StandardDeviation) - 2050f64.sqrt()).abs() < 1.0e-9);
        // Cubes: -27000 - 8000 - 8000 - 1000 + 512000 = 468000.
        let skew = 468000.0 / (4.0 * 2050f64.powf(1.5));
        assert!((get(StackMode::Skewness) - (127.5 + 42.5 * skew)).abs() < 1.0e-9);
        let fourth = 810000.0 + 160000.0 * 2.0 + 10000.0 + 40960000.0;
        assert!((get(StackMode::Kurtosis) - 42.5 * fourth / (4.0 * 2050f64.powi(2))).abs() < 1.0e-9);
        // Three values with the probability 1/5 and one with 2/5.
        let bits = 3.0 * 0.2 * 5f64.log2() + 0.4 * 2.5f64.log2();
        assert!((get(StackMode::Entropy) - bits * 255.0 / 8.0).abs() < 1.0e-9);
        assert_eq!(StackMode::Median.value(&mut [10, 20, 30, 40]), 25.0);
    }

    #[test]
    fn equal_values_and_single_values_are_finite() {
        for m in StackMode::ALL {
            for v in [vec![], vec![7u8], vec![9; 6]] {
                assert!(m.value(&mut v.clone()).is_finite(), "{m:?} {v:?}");
            }
            assert_eq!(StackMode::from_name(m.name()), Ok(Some(m)));
        }
        assert_eq!(StackMode::from_name("none"), Ok(None));
        assert!(StackMode::from_name("mode").is_err());
    }
}
