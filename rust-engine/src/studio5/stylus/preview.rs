//! Pictures of a brush for the user interface: a sample stroke and the tip.

use std::sync::Arc;

use super::brush::{Brush, PaintMode, Tip};
use super::dabs::{Dab, DabOptions, Dabs};
use super::painter::{Painter, Setup, items};
use super::pen::PenSample;
use super::stamp::{DabTip, SPAN, Stamp, TextureMap};
use super::symmetry::Map;
use super::util::IRect;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;

/// A sample stroke with the form of an S. The pressure increases and decreases again. A large
/// brush becomes smaller, so that the stroke fits into the image.
pub fn stroke_preview(brush: &Brush, w: u32, h: u32, color: Rgba8, background: Rgba8) -> Surface {
    let (w, h) = (w.clamp(8, 4096), h.clamp(8, 4096));
    let mut image = Surface::new(w, h, background);
    let mut b = brush.clone();
    let scale = (h as f32 * 0.42 / b.size).min(1.0);
    b.size = (b.size * scale).max(0.5);
    b.dual.size = (b.dual.size * scale).max(0.5);
    b.texture.scale = (b.texture.scale * scale.max(0.35)).max(1.0);
    b.smoothing.amount = 0.0;
    b.mode = PaintMode::default();
    let margin = (h as f32 * 0.28).min(w as f32 * 0.2);
    let n = 96;
    let samples: Vec<PenSample> = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let x = margin + (w as f32 - 2.0 * margin) * t;
            let y = h as f32 * (0.5 - 0.2 * (t * std::f32::consts::TAU).sin());
            let lean = 35.0 * (t * 3.0).cos();
            PenSample {
                tilt_x: Some(lean),
                tilt_y: Some(-25.0),
                ..PenSample::pen(x, y, (t * std::f32::consts::PI).sin().max(0.03).powf(0.8), 7.0 * i as f64)
            }
        })
        .collect();
    let unit = |c: Rgba8| [c.r, c.g, c.b].map(|v| v as f32 / 255.0);
    let options = DabOptions { color: unit(color), background: [0.45, 0.62, 0.3], ..DabOptions::default() };
    let clip = IRect::new(0, 0, w as i32, h as i32);
    let second = if b.mixer.enabled { None } else { b.dual_brush() };
    let t = &b.texture;
    let setup = Setup {
        deep: None,
        w: w as usize,
        h: h as usize,
        channels: 4,
        origin: (0, 0),
        clip,
        mode: b.mode,
        component: None,
        alpha_lock: false,
        opacity: b.opacity / 100.0,
        color: unit(color),
        color_per_dab: b.color.enabled && !b.mixer.enabled,
        texture: if t.enabled && !t.each_tip { TextureMap::new(t).map(|m| (Arc::new(m), t.depth / 100.0)) } else { None },
        dual: second.is_some().then_some(b.dual.mode),
        wet_edges: b.wet_edges,
        wet: b.mixer.enabled,
        seed: options.seed,
    };
    let wells = b.mixer.enabled.then(|| vec![super::mixer::MixerState::new(b.mixer)]);
    let mut painter = Painter::new(setup, wells);
    let mut dabs = Dabs::new(Arc::new(b), options.clone());
    dabs.push(&samples);
    dabs.finish();
    let texture = dabs.texture().cloned();
    let main: Vec<Dab> = dabs.collect();
    painter.add(&items(&main, &[Map::IDENTITY], false, &clip), texture.as_ref(), &image.data, false);
    if let Some(s) = second {
        let mut d = Dabs::new(Arc::new(s), DabOptions { seed: 77, ..options });
        d.push(&samples);
        d.finish();
        let dabs: Vec<Dab> = d.collect();
        painter.add(&items(&dabs, &[Map::IDENTITY], true, &clip), None, &image.data, false);
    }
    painter.composite(&mut image.data, None);
    image
}

/// The coverage of the tip in a square image, black on a transparent background.
pub fn tip_preview(brush: &Brush, side: u32) -> Surface {
    let side = side.clamp(8, 1024);
    let mut out = Surface::blank(side, side);
    let r = side as f32 * 0.45;
    let tip = match &brush.tip {
        Tip::Sampled(s) => match s.images.first() {
            Some(i) => DabTip::Image(i.clone()),
            None => return out,
        },
        Tip::Round { hardness } => DabTip::Round { hardness: hardness / 100.0 },
        _ => DabTip::Round { hardness: 1.0 },
    };
    // A soft tip is larger than its nominal size.
    let r = if let DabTip::Round { hardness } = tip { r / (2.0 - hardness) } else { r };
    let (s, c) = brush.angle.to_radians().sin_cos();
    let ry = r * brush.roundness / 100.0;
    let Some(stamp) = Stamp::new(&tip, (side as f32 / 2.0, side as f32 / 2.0), [c * r, s * ry, -s * r, c * ry], false) else { return out };
    for y in 0..side as usize {
        for x0 in (0..side as usize).step_by(SPAN) {
            let mut row = [0.0f32; SPAN];
            let n = SPAN.min(side as usize - x0);
            stamp.cover_row(y as i32, x0 as i32, &mut row[..n]);
            for (i, v) in row[..n].iter().enumerate() {
                out.data[(y * side as usize + x0 + i) * 4 + 3] = (v * 255.0 + 0.5) as u8;
            }
        }
    }
    out
}
