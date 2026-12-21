//! Images and masks that the commands read: merged pixels, layers, masks, channels and paths.

use rayon::prelude::*;
use serde_json::Value;

use super::mask;
use crate::rt_core::color::luma_u8;
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::outline::{FillRule, Outline};
use crate::studio5::params::Params;

/// The image in document size: all visible layers, or the pixels of the active layer.
pub fn image(s: &StudioSession, all_layers: bool) -> Result<Surface, String> {
    if all_layers {
        let img = s.composite_output();
        // The other functions rely on the size of the document.
        return if (img.w, img.h) == (s.doc.w, s.doc.h) { Ok(img) } else { Err("The document has no merged image".into()) };
    }
    let layer = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
    if !layer.has_pixels {
        return Err("The active layer has no pixels. Use `sampleAllLayers` or select a pixel layer.".into());
    }
    Ok(place(&layer.pixels, layer.offset_x, layer.offset_y, s.doc.w, s.doc.h))
}

/// An image from its RGBA values.
pub fn surface(w: u32, h: u32, data: Vec<u8>) -> Surface {
    debug_assert_eq!(data.len(), w as usize * h as usize * 4);
    Surface { w, h, data, ..Surface::blank(1, 1) }
}

/// Puts an image at a position on a transparent canvas of `w` x `h` pixels.
pub fn place(src: &Surface, x: i32, y: i32, w: u32, h: u32) -> Surface {
    if (x, y, w, h) == (0, 0, src.w, src.h) {
        return src.clone_surface();
    }
    let mut out = Surface::blank(w, h);
    let (sw, sh) = (src.w as i64, src.h as i64);
    let (x, y) = (x as i64, y as i64);
    let (x0, x1) = (x.clamp(0, w as i64), (x + sw).clamp(0, w as i64));
    if x1 > x0 {
        out.data.par_chunks_mut(w as usize * 4).enumerate().for_each(|(row, dst)| {
            let sy = row as i64 - y;
            if sy >= 0 && sy < sh {
                let from = (sy * sw + x0 - x) as usize * 4;
                let n = (x1 - x0) as usize * 4;
                dst[x0 as usize * 4..][..n].copy_from_slice(&src.data[from..from + n]);
            }
        });
    }
    out
}

/// The alpha of an image as a mask.
pub fn alpha(img: &Surface) -> Mask8 {
    channel_of(img, 3)
}

/// One of the four channels of an image as a mask.
pub fn channel_of(img: &Surface, c: usize) -> Mask8 {
    Mask8 { w: img.w, h: img.h, data: img.data.par_chunks_exact(4).with_min_len(4096).map(|p| p[c]).collect() }
}

/// The luminosity of an image as a mask. Transparent pixels are black.
pub fn luminosity(img: &Surface) -> Mask8 {
    let data = img
        .data
        .par_chunks_exact(4)
        .with_min_len(4096)
        .map(|p| mask::mul(luma_u8(p[0], p[1], p[2]), p[3]))
        .collect();
    Mask8 { w: img.w, h: img.h, data }
}

/// Finds a layer by `layerId`, or `layer` as an index from the bottom or a name. Without a
/// parameter, the result is the active layer.
pub fn layer<'a>(s: &'a StudioSession, p: &Params) -> Result<&'a Layer, String> {
    if let Some(v) = p.get("layerId") {
        let id = v.as_u64().and_then(|id| u32::try_from(id).ok()).ok_or("`layerId` must be a whole number")?;
        return s.doc.layers.iter().find(|l| l.id == id).ok_or_else(|| format!("There is no layer with the id {id}"));
    }
    match p.get("layer") {
        None => s.doc.layers.get(s.active_layer_idx()).ok_or_else(|| "The document has no layer".into()),
        Some(Value::String(name)) if name.is_empty() => {
            s.doc.layers.get(s.active_layer_idx()).ok_or_else(|| "The document has no layer".into())
        }
        Some(Value::String(name)) => {
            s.doc.layers.iter().find(|l| l.name == name.as_bytes()).ok_or_else(|| format!("There is no layer with the name `{name}`"))
        }
        Some(v) => v
            .as_u64()
            .and_then(|i| s.doc.layers.get(usize::try_from(i).ok()?))
            .ok_or_else(|| "`layer` must be the name of a layer or its number from the bottom, from 0".into()),
    }
}

/// The transparency of a layer in document size.
pub fn layer_transparency(s: &StudioSession, layer: &Layer) -> Result<Mask8, String> {
    if !layer.has_pixels {
        return Err(format!("The layer `{}` has no pixels", String::from_utf8_lossy(&layer.name)));
    }
    Ok(alpha(&place(&layer.pixels, layer.offset_x, layer.offset_y, s.doc.w, s.doc.h)))
}

pub fn layer_mask(s: &StudioSession, layer: &Layer) -> Result<Mask8, String> {
    if !layer.has_mask {
        return Err(format!("The layer `{}` has no mask", String::from_utf8_lossy(&layer.name)));
    }
    Ok(mask::fit(&layer.mask, s.doc.w, s.doc.h))
}

/// The inside of a path. `path` is the name of a path or its number from 0. Without a
/// parameter, the result is the active path.
pub fn path(s: &StudioSession, p: &Params, rule: FillRule) -> Result<Mask8, String> {
    let path = match p.get("path") {
        None => s.paths.get(s.active_path_idx),
        Some(Value::String(name)) if name.is_empty() => s.paths.get(s.active_path_idx),
        Some(Value::String(name)) => s.paths.iter().find(|v| v.name == *name),
        Some(v) => v.as_u64().and_then(|i| s.paths.get(usize::try_from(i).ok()?)),
    }
    .ok_or("There is no such path")?;
    if path.nodes.len() < 2 {
        return Err(format!("The path `{}` has less than 2 points", path.name));
    }
    let mut o = Outline::new();
    o.move_to(path.nodes[0].x, path.nodes[0].y);
    // An open path is closed with a straight line, as for a fill.
    let n = path.nodes.len();
    for i in 1..n + path.closed as usize {
        let (a, b) = (path.nodes[i - 1], path.nodes[i % n]);
        o.cubic_to(a.x + a.out_dx, a.y + a.out_dy, b.x + b.in_dx, b.y + b.in_dy, b.x, b.y);
    }
    o.close();
    Ok(o.fill(s.doc.w, s.doc.h, rule))
}

/// The names of the tonal masks in JSON.
pub const TONES: &[&str] = &["lights", "darks", "midtones"];

/// A luminosity mask.
///
/// Level 1 of the lights is the luminosity. Each higher level multiplies the mask by the
/// luminosity, so it selects fewer and brighter pixels. The darks do the same with the
/// inverse image. The midtones are all pixels without the lights and the darks of the level.
pub fn tones(lum: &Mask8, kind: usize, level: u32) -> Mask8 {
    let n = level.clamp(1, 16) as i32;
    let table: [u8; 256] = std::array::from_fn(|v| {
        let l = v as f64 / 255.0;
        let (light, dark) = (l.powi(n), (1.0 - l).powi(n));
        let t = match kind {
            0 => light,
            1 => dark,
            _ => (1.0 - light) * (1.0 - dark),
        };
        (t * 255.0 + 0.5) as u8
    });
    mask::map(lum, |v| table[v as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    #[test]
    fn place_cuts_the_image_at_the_canvas() {
        let mut src = Surface::blank(4, 3);
        for i in 0..12u32 {
            src.set_pixel(i % 4, i / 4, Rgba8::new(i as u8 + 1, 0, 0, 255));
        }
        for (x, y) in [(0, 0), (2, 1), (-1, -2), (-9, 0), (9, 9), (i32::MIN, i32::MAX)] {
            let out = place(&src, x, y, 5, 4);
            for py in 0..4i64 {
                for px in 0..5i64 {
                    let (sx, sy) = (px - x as i64, py - y as i64);
                    let want = if (0..4).contains(&sx) && (0..3).contains(&sy) { (sy * 4 + sx + 1) as u8 } else { 0 };
                    assert_eq!(out.get_pixel(px as u32, py as u32).r, want, "offset {x},{y} at {px},{py}");
                }
            }
        }
    }

    #[test]
    fn luminosity_masks_have_known_values() {
        let m = Mask8 { w: 3, h: 1, data: vec![0, 128, 255] };
        assert_eq!(tones(&m, 0, 1).data, [0, 128, 255]);
        assert_eq!(tones(&m, 0, 2).data, [0, 64, 255]);
        assert_eq!(tones(&m, 1, 1).data, [255, 127, 0]);
        assert_eq!(tones(&m, 1, 3).data, [255, 32, 0]);
        // Basic midtones never select more than 25 %. The next levels are wider.
        assert_eq!(tones(&m, 2, 1).data, [0, 64, 0]);
        assert_eq!(tones(&m, 2, 2).data, [0, 143, 0]);
        assert_eq!(tones(&m, 2, 3).data, [0, 196, 0]);
    }
}
