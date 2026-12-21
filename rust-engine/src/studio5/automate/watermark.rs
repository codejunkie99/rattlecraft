//! A mark over the image: text or a picture, one time or as a pattern.

use std::path::Path;

use serde_json::{Value, json};

use super::expr::Pattern;
use super::images::{draw, load, place, rotate, text, with_shadow};
use super::resample::resize;
use super::scope::SessionScope;
use super::text_param;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;
use crate::text_engine::{TextAlign, TypeFont};

pub const FONTS: &[&str] = &["regular", "medium", "semibold", "mono"];

pub fn watermark(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (w, h) = (s.doc.w, s.doc.h);
    let long = w.max(h) as f32;
    let image = text_param(p, "image")?;
    let size = p.f32("size", if image.is_some() { 20.0 } else { 4.0 }, 0.1..=100.0)?;
    let opacity = p.f32("opacity", 60.0, 1.0..=100.0)?;
    let color = p.color("color", Rgba8::white())?;
    let shadow = p.bool("shadow", image.is_none())?;
    let tile = p.bool("tile", false)?;
    let angle = p.f32("angle", 0.0, -360.0..=360.0)?;
    let margin = p.f32("margin", 2.0, -50.0..=50.0)?;
    let spacing = p.f32("spacing", 60.0, 0.0..=1000.0)?;
    let position = p.str_or("position", "bottomRight")?;
    let font = p.str_or("font", "semibold")?;
    if !FONTS.contains(&font) {
        return Err(format!("`font` must be one of {}", FONTS.join(", ")));
    }
    let (mut stamp, shown) = match image {
        // The size of a picture is its width in percent of the longest side.
        Some(path) => {
            let px = load(s, Path::new(path)).map_err(|e| format!("Cannot use the picture {path}: {e}"))?;
            let k = (long * size / 100.0).max(1.0) / px.w.max(1) as f32;
            let side = |v: u32| (v as f32 * k).round().clamp(1.0, 16384.0) as u32;
            (resize(&px, side(px.w), side(px.h)), path.to_string())
        }
        // The size of a text is the height of its letters in percent of the longest side.
        None => {
            let pattern = Pattern::parse(text_param(p, "text")?.unwrap_or("© {doc.name}"))?;
            let shown = pattern.text(&SessionScope::new(s))?;
            if shown.trim().is_empty() {
                return Err("The text of the watermark is empty".into());
            }
            (text(&shown, TypeFont::from_key(font), long * size / 100.0, color, TextAlign::Center), shown)
        }
    };
    if shadow {
        stamp = with_shadow(&stamp, (long * size / 100.0 / 14.0).round().clamp(1.0, 24.0) as u32);
    }
    let stamp = rotate(&stamp, angle);
    let mut layer_px = Surface::new(w, h, Rgba8::transparent());
    let mut count = 0u32;
    if tile {
        // Each second row moves by half a step.
        let gap = 1.0 + spacing / 100.0;
        let step = |v: u32| ((v as f32 * gap).round() as i32).max(4);
        let (dx, dy) = (step(stamp.w), step(stamp.h));
        let (mut y, mut row) = (-(stamp.h as i32) / 2, 0);
        while y < h as i32 {
            let mut x = -(stamp.w as i32) / 2 - if row % 2 == 1 { dx / 2 } else { 0 };
            while x < w as i32 {
                draw(&mut layer_px, &stamp, x, y);
                count += 1;
                x += dx;
            }
            y += dy;
            row += 1;
        }
    } else {
        let (x, y) = place((w, h), (stamp.w, stamp.h), position, (long * margin / 100.0).round() as i32)?;
        draw(&mut layer_px, &stamp, x, y);
        count = 1;
    }
    let bounds = layer_px.opaque_bounds();
    if bounds.is_empty() {
        return Err("The watermark is outside the image".into());
    }
    let mut layer = Layer::new_raster(0, b"Watermark", w, h, Rgba8::transparent());
    layer.pixels = layer_px;
    layer.opacity = (opacity * 2.55).round() as u8;
    s.push_history("Watermark");
    s.doc.add_layer(layer);
    s.dirty = true;
    Ok(
        json!({"ok": true, "marks": count, "content": shown, "x": bounds.x, "y": bounds.y, "width": bounds.w, "height": bounds.h, "layer": s.active_layer_idx()}),
    )
}
