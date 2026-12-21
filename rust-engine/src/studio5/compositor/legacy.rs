//! The one place that converts the effects of the base format to a [`LayerStyle`].
//!
//! The conversion keeps the look of old documents: the same colors, offsets and opacity, and
//! a blur with the same variance.

use std::sync::{Arc, LazyLock};

use super::options::BlendOptions;
use super::style::*;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::LayerEffects;
use crate::rt_core::raster::Surface;
use crate::studio_pro3::ExtendedLayerStyle;

const NORMAL: BlendMode = BlendMode::Normal;

/// The size of three box filters with the variance of the single box filter of the base.
pub fn size_of_blur(blur: u8) -> f32 {
    if blur == 0 {
        return 0.0;
    }
    let r = (blur / 2 + 1) as f32;
    let variance = r * (r + 1.0) / 3.0;
    1.5 * ((1.0 + 4.0 * variance).sqrt() - 1.0)
}

/// The value of the base format for a size. The inverse of [`size_of_blur`].
pub fn blur_of_size(size: f32) -> u8 {
    (0..=255u8).min_by(|a, b| (size_of_blur(*a) - size).abs().total_cmp(&(size_of_blur(*b) - size).abs())).unwrap_or(0)
}

fn rgb(c: Rgba8) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn unit(v: u8) -> f32 {
    v as f32 / 255.0
}

/// The 8 pixel checkerboard of the old pattern overlay.
static CHECKER: LazyLock<Arc<Surface>> = LazyLock::new(|| {
    let mut s = Surface::blank(16, 16);
    for y in 0..16 {
        for x in 0..16 {
            let v = if (x / 8 + y / 8) % 2 == 0 { 230 } else { 140 };
            s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
        }
    }
    Arc::new(s)
});

/// The wave of the old satin. The periods are close to the ones of the old formula and fit
/// into a tile.
static WAVE: LazyLock<Arc<Surface>> = LazyLock::new(|| {
    let mut s = Surface::blank(157, 251);
    for y in 0..251 {
        for x in 0..157 {
            let phase = (x as f32 * 2.0 / 157.0 + y as f32 * 2.0 / 251.0) * std::f32::consts::TAU;
            s.set_pixel(x, y, Rgba8::new(255, 255, 255, ((phase.sin() * 0.5 + 0.5) * 255.0 + 0.5) as u8));
        }
    }
    Arc::new(s)
});

fn pattern(name: &str, tile: &Arc<Surface>) -> EffectFill {
    EffectFill::Pattern(PatternFill {
        name: name.into(),
        tile: Some(tile.clone()),
        scale: 1.0,
        offset: (0.0, 0.0),
        link_with_layer: false,
    })
}

/// The image of a pattern that only the conversion uses.
pub fn builtin_pattern(name: &str) -> Option<Arc<Surface>> {
    match name {
        "RattleCraft Checker" => Some(CHECKER.clone()),
        "RattleCraft Wave" => Some(WAVE.clone()),
        _ => None,
    }
}

/// Converts the old effects. `None` if the layer has no visible effect and no "Blend If".
pub fn convert(e: &LayerEffects, x: Option<&ExtendedLayerStyle>) -> Option<(LayerStyle, BlendOptions)> {
    let mut s = LayerStyle { enabled: true, ..LayerStyle::default() };
    let mut any = false;
    if e.effects_enabled {
        if e.drop_shadow_on {
            let (dx, dy) = (e.drop_shadow_dx as f32, e.drop_shadow_dy as f32);
            s.drop_shadows.push(Shadow {
                enabled: true,
                blend: NORMAL,
                color: rgb(e.drop_shadow_color),
                opacity: unit(e.drop_shadow_opacity),
                angle_deg: if dx == 0.0 && dy == 0.0 { 0.0 } else { dy.atan2(-dx).to_degrees() },
                use_global_light: false,
                distance: dx.hypot(dy),
                spread: 0.0,
                size: size_of_blur(e.drop_shadow_blur),
                contour: Contour::default(),
                noise: 0.0,
                knocks_out: false,
            });
            any = true;
        }
        if e.outer_glow_on {
            s.outer_glow = Some(Glow {
                enabled: true,
                blend: NORMAL,
                opacity: unit(e.outer_glow_opacity),
                fill: EffectFill::Color(rgb(e.outer_glow_color)),
                noise: 0.0,
                precise: false,
                spread: 0.0,
                size: size_of_blur(e.outer_glow_radius),
                contour: Contour::default(),
                range: 1.0,
                jitter: 0.0,
                source: GlowSource::Edge,
            });
            any = true;
        }
        if e.color_overlay_on {
            s.overlays.push(Overlay {
                enabled: true,
                blend: NORMAL,
                opacity: unit(e.color_overlay_opacity),
                fill: EffectFill::Color(rgb(e.color_overlay_color)),
            });
            any = true;
        }
        if e.stroke_on && e.stroke_width > 0 {
            s.strokes.push(Stroke {
                enabled: true,
                size: e.stroke_width as f32,
                position: StrokePosition::Outside,
                blend: NORMAL,
                opacity: unit(e.stroke_color.a),
                fill: EffectFill::Color(rgb(e.stroke_color)),
            });
            any = true;
        }
    }
    if let Some(x) = x {
        if x.gradient_overlay_on {
            let stop = |pos, c: Rgba8| GradientStop { pos, color: rgb(c), opacity: 1.0 };
            s.overlays.push(Overlay {
                enabled: true,
                blend: NORMAL,
                opacity: unit(x.grad_opacity),
                fill: EffectFill::Gradient(GradientFill {
                    stops: vec![stop(0.0, x.grad_start), stop(1.0, x.grad_end)],
                    style: GradientStyle::Linear,
                    angle_deg: 270.0,
                    scale: 1.0,
                    reverse: false,
                    align_with_layer: false,
                    dither: false,
                }),
            });
            any = true;
        }
        if x.pattern_overlay_on {
            let fill = pattern("RattleCraft Checker", &CHECKER);
            s.overlays.push(Overlay { enabled: true, blend: NORMAL, opacity: unit(x.pat_opacity), fill });
            any = true;
        }
        if x.satin_on {
            let fill = pattern("RattleCraft Wave", &WAVE);
            s.overlays.push(Overlay { enabled: true, blend: NORMAL, opacity: unit(x.satin_opacity) * 0.5, fill });
            any = true;
        }
        if x.inner_shadow_on {
            s.inner_shadows.push(Shadow {
                enabled: true,
                blend: NORMAL,
                color: rgb(x.inner_shadow_color),
                opacity: unit(x.inner_shadow_opacity),
                angle_deg: 0.0,
                use_global_light: false,
                distance: 0.0,
                spread: 1.0,
                size: 1.0,
                contour: Contour::default(),
                noise: 0.0,
                knocks_out: false,
            });
            any = true;
        }
        if x.inner_glow_on {
            s.inner_glow = Some(Glow {
                enabled: true,
                blend: NORMAL,
                opacity: unit(x.inner_glow_opacity),
                fill: EffectFill::Color(rgb(x.inner_glow_color)),
                noise: 0.0,
                precise: false,
                spread: 1.0,
                size: 1.0,
                contour: Contour::default(),
                range: 1.0,
                jitter: 0.0,
                source: GlowSource::Edge,
            });
            any = true;
        }
        if x.bevel_on {
            s.bevel = Some(Bevel {
                enabled: true,
                style: BevelStyle::InnerBevel,
                technique: BevelTechnique::Smooth,
                depth: unit(x.bevel_depth) * 2.0,
                up: true,
                size: 3.0,
                soften: 0.0,
                angle_deg: 135.0,
                altitude_deg: 30.0,
                use_global_light: false,
                gloss: Contour::default(),
                highlight_blend: BlendMode::Screen,
                highlight_color: [255; 3],
                highlight_opacity: 0.75,
                shadow_blend: BlendMode::Multiply,
                shadow_color: [0; 3],
                shadow_opacity: 0.75,
                contour: Contour::default(),
            });
            any = true;
        }
        let range = |lo: u8, hi: u8| {
            if (lo, hi) == (0, 255) { [0, 0, 255, 255] } else { [lo.saturating_sub(16), lo, hi, hi.saturating_add(16)] }
        };
        let gray = BlendRange {
            this_layer: range(x.blend_if_this_lo, x.blend_if_this_hi),
            underlying: range(x.blend_if_under_lo, x.blend_if_under_hi),
        };
        if gray != BlendRange::default() {
            s.blend_if[0] = gray;
            any = true;
        }
    }
    // The old renderer changed the pixel color before the blend with the layers below.
    any.then(|| (s, BlendOptions { blend_interior_as_group: true, ..BlendOptions::default() }))
}
