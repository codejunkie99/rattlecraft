//! Gradients with separate color and opacity stops, for the Gradient Map adjustment.
//!
//! The stops of layer styles have no midpoints and keep the color and the opacity in one stop.
//! [`Gradient::from_style`] and [`Gradient::to_style`] convert between the two forms.

use serde::{Deserialize, Serialize};

use super::tone::{lerp, linear_to_oklab, oklab_to_linear, to_byte, transfer, unit3};
use crate::studio5::compositor::style::GradientStop;

/// The number of equal parts of the gradient table. Photoshop stores stop positions in the same
/// units, so each stop is at an entry of the table.
pub const TABLE_PARTS: usize = 4096;
const MAX_STOPS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorStop {
    /// Position from 0 to 1.
    pub pos: f32,
    pub color: [u8; 3],
    /// The place of the middle color between this stop and the next stop, from 0 to 1.
    pub midpoint: f32,
}

impl Default for ColorStop {
    fn default() -> Self {
        Self { pos: 0.0, color: [0; 3], midpoint: 0.5 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpacityStop {
    pub pos: f32,
    /// Opacity from 0 to 1.
    pub opacity: f32,
    /// The place of the middle opacity between this stop and the next stop, from 0 to 1.
    pub midpoint: f32,
}

impl Default for OpacityStop {
    fn default() -> Self {
        Self { pos: 0.0, opacity: 1.0, midpoint: 0.5 }
    }
}

/// The color space in which a gradient mixes two colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GradientMethod {
    /// Mixes the encoded values, as older versions of Photoshop do.
    #[default]
    Classic,
    /// Mixes in Oklab, so the steps look equal.
    Perceptual,
    /// Mixes in linear light.
    Linear,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Gradient {
    pub colors: Vec<ColorStop>,
    /// Empty means opaque.
    pub opacities: Vec<OpacityStop>,
    /// 0 to 100. 0 draws straight lines between the stops. 100 draws a smooth curve.
    pub smoothness: i32,
}

impl Default for Gradient {
    fn default() -> Self {
        Self::two([0; 3], [255; 3])
    }
}

/// The part of the gradient bar under the pointer. The number is the index of the stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientHit {
    Stop(usize),
    /// The midpoint between this stop and the next stop.
    Midpoint(usize),
}

/// One stop for the mixing code: position, value, midpoint.
type Node<const N: usize> = (f32, [f32; N], f32);

impl Gradient {
    /// An opaque gradient from one color to another.
    pub fn two(start: [u8; 3], end: [u8; 3]) -> Self {
        Self::evenly(&[start, end])
    }

    /// An opaque gradient with equal distances between the colors.
    pub fn evenly(colors: &[[u8; 3]]) -> Self {
        let last = colors.len().saturating_sub(1).max(1) as f32;
        let stop = |(i, &color): (usize, &[u8; 3])| ColorStop { pos: i as f32 / last, color, midpoint: 0.5 };
        Self { colors: colors.iter().enumerate().map(stop).collect(), opacities: Vec::new(), smoothness: 100 }
    }

    pub fn from_style(stops: &[GradientStop]) -> Self {
        let opaque = stops.iter().all(|s| s.opacity >= 1.0);
        Self {
            colors: stops.iter().map(|s| ColorStop { pos: s.pos, color: s.color, midpoint: 0.5 }).collect(),
            opacities: match opaque {
                true => Vec::new(),
                false => stops.iter().map(|s| OpacityStop { pos: s.pos, opacity: s.opacity, midpoint: 0.5 }).collect(),
            },
            smoothness: 0,
        }
    }

    /// The gradient as stops of a layer style. It has one stop at each color stop, opacity stop
    /// and midpoint.
    pub fn to_style(&self, method: GradientMethod) -> Vec<GradientStop> {
        let mut at: Vec<f32> = self.colors.iter().map(|s| s.pos).chain(self.opacities.iter().map(|s| s.pos)).collect();
        at.extend(self.colors.windows(2).filter(|w| w[0].midpoint != 0.5).map(|w| lerp(w[0].pos, w[1].pos, w[0].midpoint)));
        at.extend(self.opacities.windows(2).filter(|w| w[0].midpoint != 0.5).map(|w| lerp(w[0].pos, w[1].pos, w[0].midpoint)));
        at.sort_by(f32::total_cmp);
        at.dedup();
        at.iter()
            .map(|&pos| {
                let [r, g, b, opacity] = self.color_at(pos, method);
                GradientStop { pos, color: [to_byte(r), to_byte(g), to_byte(b)], opacity }
            })
            .collect()
    }

    /// Sorts the stops, and gives an error for data that is not a gradient.
    pub fn validate(&mut self) -> Result<(), String> {
        if !(2..=MAX_STOPS).contains(&self.colors.len()) {
            return Err(format!("A gradient must have 2 to {MAX_STOPS} color stops, not {}", self.colors.len()));
        }
        if self.opacities.len() > MAX_STOPS {
            return Err(format!("A gradient must not have more than {MAX_STOPS} opacity stops"));
        }
        let unit = |v: f32| (0.0..=1.0).contains(&v);
        if !self.colors.iter().all(|s| unit(s.pos) && unit(s.midpoint))
            || !self.opacities.iter().all(|s| unit(s.pos) && unit(s.midpoint) && unit(s.opacity))
        {
            return Err("The positions, midpoints and opacities of a gradient must be between 0 and 1".into());
        }
        if !(0..=100).contains(&self.smoothness) {
            return Err("The smoothness of a gradient must be between 0 and 100".into());
        }
        // The order of two stops at the same position is the order of a hard edge, so it stays.
        self.colors.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        self.opacities.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        Ok(())
    }

    fn color_nodes(&self, method: GradientMethod) -> Vec<Node<3>> {
        let t = transfer();
        self.colors
            .iter()
            .map(|s| {
                let c = unit3(s.color);
                let c = match method {
                    GradientMethod::Classic => c,
                    GradientMethod::Linear => t.decode3(c),
                    GradientMethod::Perceptual => linear_to_oklab(t.decode3(c)),
                };
                (s.pos, c, s.midpoint)
            })
            .collect()
    }

    fn opacity_nodes(&self) -> Vec<Node<1>> {
        self.opacities.iter().map(|s| (s.pos, [s.opacity], s.midpoint)).collect()
    }

    /// The color (encoded, 0..1) and the opacity at a position from 0 to 1.
    pub fn color_at(&self, pos: f32, method: GradientMethod) -> [f32; 4] {
        let smooth = self.smoothness as f32 / 100.0;
        Self::sample(&self.color_nodes(method), &self.opacity_nodes(), pos, smooth, method)
    }

    fn sample(colors: &[Node<3>], opacities: &[Node<1>], pos: f32, smooth: f32, method: GradientMethod) -> [f32; 4] {
        let t = transfer();
        let c = mix_nodes(colors, pos, smooth).unwrap_or([0.0; 3]);
        let [r, g, b] = match method {
            GradientMethod::Classic => c,
            GradientMethod::Linear => t.encode3(c),
            GradientMethod::Perceptual => t.encode3(oklab_to_linear(c)),
        }
        .map(|v| v.clamp(0.0, 1.0));
        [r, g, b, mix_nodes(opacities, pos, smooth).map_or(1.0, |o| o[0].clamp(0.0, 1.0))]
    }

    /// The color and the opacity at [`TABLE_PARTS`] + 1 equal steps from 0 to 1.
    pub fn table(&self, method: GradientMethod, reverse: bool) -> Vec<[f32; 4]> {
        let (colors, opacities, smooth) = (self.color_nodes(method), self.opacity_nodes(), self.smoothness as f32 / 100.0);
        let at = |i: usize| {
            let i = if reverse { TABLE_PARTS - i } else { i };
            Self::sample(&colors, &opacities, i as f32 / TABLE_PARTS as f32, smooth, method)
        };
        (0..=TABLE_PARTS).map(at).collect()
    }

    // --- Functions for a gradient editor ---------------------------------------------

    /// `width` pixels of the gradient as straight RGBA bytes, for the gradient bar.
    pub fn bar(&self, width: usize, method: GradientMethod, reverse: bool) -> Vec<[u8; 4]> {
        let (colors, opacities, smooth) = (self.color_nodes(method), self.opacity_nodes(), self.smoothness as f32 / 100.0);
        (0..width)
            .map(|i| {
                let v = i as f32 / width.saturating_sub(1).max(1) as f32;
                Self::sample(&colors, &opacities, if reverse { 1.0 - v } else { v }, smooth, method).map(to_byte)
            })
            .collect()
    }

    /// The color stop or the midpoint at a position. A stop wins over a midpoint.
    pub fn hit_color(&self, pos: f32, tolerance: f32) -> Option<GradientHit> {
        hit(&self.colors.iter().map(|s| (s.pos, s.midpoint)).collect::<Vec<_>>(), pos, tolerance)
    }

    /// The opacity stop or the midpoint at a position. A stop wins over a midpoint.
    pub fn hit_opacity(&self, pos: f32, tolerance: f32) -> Option<GradientHit> {
        hit(&self.opacities.iter().map(|s| (s.pos, s.midpoint)).collect::<Vec<_>>(), pos, tolerance)
    }

    /// Adds a color stop with the color that the gradient has there. Returns its index.
    pub fn insert_color(&mut self, pos: f32, method: GradientMethod) -> Option<usize> {
        if self.colors.len() >= MAX_STOPS || !(0.0..=1.0).contains(&pos) {
            return None;
        }
        let [r, g, b, _] = self.color_at(pos, method);
        let i = self.colors.partition_point(|s| s.pos <= pos);
        self.colors.insert(i, ColorStop { pos, color: [to_byte(r), to_byte(g), to_byte(b)], midpoint: 0.5 });
        Some(i)
    }

    /// Adds an opacity stop with the opacity that the gradient has there. Returns its index.
    pub fn insert_opacity(&mut self, pos: f32) -> Option<usize> {
        if self.opacities.len() >= MAX_STOPS || !(0.0..=1.0).contains(&pos) {
            return None;
        }
        let opacity = self.color_at(pos, GradientMethod::Classic)[3];
        let i = self.opacities.partition_point(|s| s.pos <= pos);
        self.opacities.insert(i, OpacityStop { pos, opacity, midpoint: 0.5 });
        Some(i)
    }

    /// Moves a color stop. The stop can go past other stops. Returns its new index.
    pub fn move_color(&mut self, index: usize, pos: f32) -> Option<usize> {
        if index >= self.colors.len() || !pos.is_finite() {
            return None;
        }
        let mut s = self.colors.remove(index);
        s.pos = pos.clamp(0.0, 1.0);
        let i = self.colors.partition_point(|q| if s.pos >= 1.0 { true } else { q.pos <= s.pos });
        self.colors.insert(i, s);
        Some(i)
    }

    /// Removes a color stop. A gradient keeps at least two color stops.
    pub fn remove_color(&mut self, index: usize) -> bool {
        let ok = index < self.colors.len() && self.colors.len() > 2;
        if ok {
            self.colors.remove(index);
        }
        ok
    }
}

fn hit(stops: &[(f32, f32)], pos: f32, tolerance: f32) -> Option<GradientHit> {
    let near = |items: Vec<f32>| {
        let best = items.iter().enumerate().min_by(|a, b| (a.1 - pos).abs().total_cmp(&(b.1 - pos).abs()));
        best.filter(|(_, v)| (*v - pos).abs() <= tolerance).map(|(i, _)| i)
    };
    near(stops.iter().map(|s| s.0).collect())
        .map(GradientHit::Stop)
        .or_else(|| near(stops.windows(2).map(|w| lerp(w[0].0, w[1].0, w[0].1)).collect()).map(GradientHit::Midpoint))
}

/// The value of a list of stops at a position. `None` means that the list is empty.
fn mix_nodes<const N: usize>(nodes: &[Node<N>], pos: f32, smooth: f32) -> Option<[f32; N]> {
    let (first, last) = (nodes.first()?, nodes.last()?);
    if !(pos > first.0) {
        // At a hard edge at the start, the last stop at that position gives the color.
        return Some(nodes.iter().take_while(|n| n.0 <= first.0).last().unwrap_or(first).1);
    }
    if pos >= last.0 {
        return Some(last.1);
    }
    // The last stop at or before the position. The next stop is after it, so the width is not 0.
    let i = nodes.partition_point(|n| n.0 <= pos).clamp(1, nodes.len() - 1) - 1;
    let (a, b) = (&nodes[i], &nodes[i + 1]);
    let width = b.0 - a.0;
    let t = (pos - a.0) / width;
    // The midpoint moves the middle of the transition.
    let m = a.2.clamp(0.001, 0.999);
    let t = if t < m { 0.5 * t / m } else { 0.5 + 0.5 * (t - m) / (1.0 - m) };
    let slope = |k: usize, c: usize| (nodes[k + 1].1[c] - nodes[k].1[c]) / (nodes[k + 1].0 - nodes[k].0);
    let joined = |k: usize| k + 1 < nodes.len() && nodes[k + 1].0 > nodes[k].0;
    Some(std::array::from_fn(|c| {
        let straight = lerp(a.1[c], b.1[c], t);
        if smooth <= 0.0 {
            return straight;
        }
        // The slope at a stop is the harmonic mean of the slopes of its two neighbor parts. The
        // curve then never leaves the range between two stops.
        let d = slope(i, c);
        let mean = |other: f32| if other * d > 0.0 { 2.0 * other * d / (other + d) } else { 0.0 };
        let m0 = if i > 0 && joined(i - 1) { mean(slope(i - 1, c)) } else { d };
        let m1 = if joined(i + 1) { mean(slope(i + 1, c)) } else { d };
        let (t2, t3) = (t * t, t * t * t);
        let curve = a.1[c] * (2.0 * t3 - 3.0 * t2 + 1.0)
            + b.1[c] * (3.0 * t2 - 2.0 * t3)
            + width * (m0 * (t3 - 2.0 * t2 + t) + m1 * (t3 - t2));
        lerp(straight, curve, smooth)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASSIC: GradientMethod = GradientMethod::Classic;

    fn near(a: [f32; 4], b: [f32; 4]) -> bool {
        (0..4).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn two_stops_give_a_straight_line_at_any_smoothness() {
        for smoothness in [0, 50, 100] {
            let g = Gradient { smoothness, ..Gradient::default() };
            for v in [0.0, 0.2, 0.5, 0.77, 1.0] {
                assert!(near(g.color_at(v, CLASSIC), [v, v, v, 1.0]), "{v} {:?}", g.color_at(v, CLASSIC));
            }
        }
    }

    #[test]
    fn stops_midpoints_and_opacity_have_known_values() {
        let mut g = Gradient::evenly(&[[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
        g.smoothness = 0;
        g.colors[0].midpoint = 0.25;
        g.opacities = vec![
            OpacityStop { pos: 0.0, opacity: 0.0, midpoint: 0.5 },
            OpacityStop { pos: 1.0, opacity: 1.0, midpoint: 0.5 },
        ];
        assert!(near(g.color_at(0.0, CLASSIC), [1.0, 0.0, 0.0, 0.0]));
        // The middle color of the first part is at 25 % of the part.
        assert!(near(g.color_at(0.125, CLASSIC), [0.5, 0.5, 0.0, 0.125]));
        assert!(near(g.color_at(0.5, CLASSIC), [0.0, 1.0, 0.0, 0.5]));
        assert!(near(g.color_at(0.75, CLASSIC), [0.0, 0.5, 0.5, 0.75]));
        assert!(near(g.color_at(5.0, CLASSIC), [0.0, 0.0, 1.0, 1.0]));
        assert!(near(g.color_at(f32::NAN, CLASSIC), [1.0, 0.0, 0.0, 0.0]));
        let t = g.table(CLASSIC, false);
        assert_eq!(t.len(), TABLE_PARTS + 1);
        assert!(near(t[512], [0.5, 0.5, 0.0, 0.125]));
        let r = g.table(CLASSIC, true);
        assert!(near(r[TABLE_PARTS - 512], t[512]) && near(r[0], t[TABLE_PARTS]));
    }

    #[test]
    fn the_methods_mix_in_different_color_spaces() {
        let g = Gradient::two([0, 0, 0], [255, 255, 255]);
        // Half of the light is the encoded value 0.7354. Half of the Oklab lightness is
        // 0.125 of the light, which is the encoded value 0.3886.
        assert!((g.color_at(0.5, CLASSIC)[0] - 0.5).abs() < 1e-5);
        assert!((g.color_at(0.5, GradientMethod::Linear)[0] - 0.735_36).abs() < 1e-4);
        assert!((g.color_at(0.5, GradientMethod::Perceptual)[1] - 0.388_57).abs() < 1e-3);
        // The stops keep their exact color in each method.
        let g = Gradient::two([250, 20, 130], [3, 99, 201]);
        for m in [CLASSIC, GradientMethod::Linear, GradientMethod::Perceptual] {
            assert_eq!(g.bar(3, m, false)[0], [250, 20, 130, 255]);
            assert_eq!(g.bar(3, m, true)[0], [3, 99, 201, 255]);
        }
    }

    #[test]
    fn a_smooth_gradient_stays_between_the_stops() {
        let g = Gradient::evenly(&[[0; 3], [40; 3], [200; 3], [210; 3], [90; 3]]);
        let t = g.table(CLASSIC, false);
        let part = TABLE_PARTS / 4;
        for (i, w) in [(0, 40), (40, 200), (200, 210), (90, 210)].iter().enumerate() {
            for e in &t[i * part..=(i + 1) * part] {
                assert!(e[0] * 255.0 >= w.0 as f32 - 0.01 && e[0] * 255.0 <= w.1 as f32 + 0.01, "{i} {e:?}");
            }
        }
        // The slope has no jump at the second stop. Without smoothness, it changes by a factor of 4.
        let slope = |t: &[[f32; 4]], i: usize| (t[i + 1][0] - t[i - 1][0]) * 0.5;
        assert!((slope(&t, part - 2) / slope(&t, part + 2) - 1.0).abs() < 0.05);
        let t = Gradient { smoothness: 0, ..g }.table(CLASSIC, false);
        assert!(slope(&t, part + 2) / slope(&t, part - 2) > 3.9);
    }

    #[test]
    fn a_hard_edge_has_no_transition() {
        let mut g = Gradient::evenly(&[[0; 3], [0; 3], [255; 3], [255; 3]]);
        g.colors[1].pos = 0.5;
        g.colors[2].pos = 0.5;
        assert!(g.validate().is_ok());
        assert_eq!((g.color_at(0.499, CLASSIC)[0], g.color_at(0.5, CLASSIC)[0]), (0.0, 1.0));
        g.colors.iter_mut().for_each(|s| s.pos = 0.0);
        assert_eq!(g.color_at(0.0, CLASSIC)[0], 1.0, "all stops at one position");
    }

    #[test]
    fn bad_gradients_give_an_error() {
        let ok = Gradient::default();
        let bad = |f: &dyn Fn(&mut Gradient)| {
            let mut g = ok.clone();
            f(&mut g);
            g.validate().is_err()
        };
        assert!(bad(&|g| g.colors.truncate(1)));
        assert!(bad(&|g| g.colors[0].pos = f32::NAN));
        assert!(bad(&|g| g.colors[0].midpoint = 1.5));
        assert!(bad(&|g| g.smoothness = 101));
        assert!(bad(&|g| g.opacities.push(OpacityStop { opacity: 2.0, ..OpacityStop::default() })));
        assert!(bad(&|g| g.colors = vec![ColorStop::default(); 300]));
        let empty = Gradient { colors: vec![], opacities: vec![], smoothness: 100 };
        assert_eq!(empty.color_at(0.5, CLASSIC), [0.0, 0.0, 0.0, 1.0], "no panic without a check");
    }

    #[test]
    fn the_editor_functions_find_and_change_stops() {
        let mut g = Gradient::default();
        assert_eq!(g.hit_color(0.02, 0.03), Some(GradientHit::Stop(0)));
        assert_eq!(g.hit_color(0.51, 0.03), Some(GradientHit::Midpoint(0)));
        assert_eq!(g.hit_color(0.3, 0.03), None);
        assert_eq!(g.insert_color(0.25, CLASSIC), Some(1));
        assert_eq!(g.colors[1].color, [64, 64, 64]);
        assert_eq!(g.move_color(1, 2.0), Some(2), "the stop goes to the end");
        assert_eq!(g.move_color(2, 0.5), Some(1));
        assert!(g.remove_color(1) && !g.remove_color(0));
        assert_eq!((g.insert_opacity(0.5), g.opacities[0].opacity), (Some(0), 1.0));
        assert_eq!(g.hit_opacity(0.5, 0.01), Some(GradientHit::Stop(0)));
        assert!(g.bar(0, CLASSIC, false).is_empty() && g.bar(1, CLASSIC, false).len() == 1);
    }

    #[test]
    fn style_stops_convert_in_both_directions() {
        let style = vec![
            GradientStop { pos: 0.0, color: [10, 20, 30], opacity: 1.0 },
            GradientStop { pos: 0.4, color: [200, 100, 0], opacity: 0.5 },
            GradientStop { pos: 1.0, color: [255, 255, 255], opacity: 0.0 },
        ];
        let g = Gradient::from_style(&style);
        let back = g.to_style(CLASSIC);
        assert_eq!(back.len(), 3);
        for (a, b) in style.iter().zip(&back) {
            assert!(a.pos == b.pos && a.color == b.color && (a.opacity - b.opacity).abs() < 1e-6);
        }
        let mut m = Gradient::default();
        m.colors[0].midpoint = 0.2;
        let stops = m.to_style(CLASSIC);
        assert_eq!((stops.len(), stops[1].pos, stops[1].color), (3, 0.2, [128, 128, 128]));
    }
}
