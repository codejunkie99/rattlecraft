//! Wet paint: a brush that takes colors from the canvas and mixes them with its own color.
//!
//! The brush has two stores. The reservoir has the foreground color and becomes empty during
//! the stroke. The pickup has the paint from the canvas for each part of the tip, so that the
//! brush draws streaks of the colors that it crosses.

use super::brush::Mixer;
use super::painter::Item;

/// Cells in one row of the pickup.
const CELLS: usize = 24;

#[derive(Clone, Debug)]
pub struct MixerState {
    settings: Mixer,
    /// Color multiplied by the amount of paint, and the amount, for each part of the tip.
    pickup: Vec<[f32; 4]>,
    last: Option<(f32, f32)>,
}

impl MixerState {
    pub fn new(settings: Mixer) -> Self {
        Self { settings, pickup: vec![[0.0; 4]; CELLS * CELLS], last: None }
    }

    /// Takes paint from the canvas. `read` returns a pixel with the color multiplied by alpha.
    pub fn pick_up(&mut self, item: &Item, origin: (i32, i32), read: impl Fn(i32, i32) -> Option<[f32; 4]>) {
        let center = item.stamp.to_document(0.0, 0.0);
        let moved = self.last.map_or(0.0, |l| (center.0 - l.0).hypot(center.1 - l.1));
        self.last = Some(center);
        let wet = self.settings.wet / 100.0 * item.dab.wetness;
        // A complete exchange of the paint needs a movement of about a half of the tip.
        let rate = wet * (1.0 - (-3.0 * moved / item.dab.size.max(1.0)).exp());
        if rate <= 0.0 {
            return;
        }
        let step = 2.0 / CELLS as f32;
        for (i, p) in self.pickup.iter_mut().enumerate() {
            let (u, v) = (((i % CELLS) as f32 + 0.5) * step - 1.0, ((i / CELLS) as f32 + 0.5) * step - 1.0);
            if u * u + v * v > 1.2 {
                continue;
            }
            let (mut sum, mut n) = ([0.0f32; 4], 0.0f32);
            for (du, dv) in [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
                let (x, y) = item.stamp.to_document(u + du * step, v + dv * step);
                if let Some(c) = read(x.floor() as i32 - origin.0, y.floor() as i32 - origin.1) {
                    for k in 0..4 {
                        sum[k] += c[k];
                    }
                    n += 1.0;
                }
            }
            if n > 0.0 {
                // A transparent canvas has no paint, so it does not dilute the pickup.
                let c = sum.map(|v| v / n);
                let keep = 1.0 - rate * c[3];
                for k in 0..4 {
                    p[k] = p[k] * keep + c[k] * rate;
                }
            }
        }
    }

    fn cell(&self, u: f32, v: f32) -> [f32; 4] {
        let at = |t: f32| ((t + 1.0) * 0.5 * CELLS as f32 - 0.5).clamp(0.0, CELLS as f32 - 1.0);
        let (x, y) = (at(u), at(v));
        let (i, j) = (x as usize, y as usize);
        let (fx, fy) = (x - i as f32, y - j as f32);
        let (i1, j1) = ((i + 1).min(CELLS - 1), (j + 1).min(CELLS - 1));
        let g = |i: usize, j: usize| self.pickup[j * CELLS + i];
        let (a, b, c, d) = (g(i, j), g(i1, j), g(i, j1), g(i1, j1));
        [0, 1, 2, 3].map(|k| (a[k] + (b[k] - a[k]) * fx) * (1.0 - fy) + (c[k] + (d[k] - c[k]) * fx) * fy)
    }

    /// Paints a row of pixels with the mixture. `at` is the document position of the first pixel.
    pub fn deposit(&self, item: &Item, at: (i32, i32), cover: &[f32], canvas: &mut [[f32; 4]]) {
        let dab = item.dab;
        let load = self.settings.load / 100.0;
        // The reservoir of a full brush is enough for about 60 times the size.
        let left = (-dab.distance / (60.0 * load * load * dab.size.max(1.0))).exp();
        let mix = self.settings.mix / 100.0 * dab.mix;
        for (i, (c, out)) in cover.iter().zip(canvas).enumerate() {
            if *c <= 0.0 {
                continue;
            }
            let (u, v) = item.stamp.to_tip((at.0 + i as i32) as f32 + 0.5, at.1 as f32 + 0.5);
            let p = self.cell(u, v);
            // Shares of the canvas paint and of the reservoir in the mixture.
            let canvas_part = mix * p[3];
            let own = (1.0 - canvas_part) * left;
            let sum = canvas_part + own;
            if sum <= 1e-4 {
                continue;
            }
            let strength = (c * dab.flow * dab.opacity * sum).min(1.0);
            for k in 0..3 {
                let picked = if p[3] > 1e-4 { p[k] / p[3] } else { 0.0 };
                let color = (picked * canvas_part + dab.color[k] * own) / sum;
                out[k] += (color - out[k]) * strength;
            }
            out[3] += (1.0 - out[3]) * strength;
        }
    }
}
