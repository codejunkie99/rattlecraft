//! Opens image files for scripts, and draws text and pictures at a position.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use super::output::MAX_PIXEL_SIDE;
use super::resample::resize;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec, rasterize_type_layer};

/// Extensions that a folder scan accepts.
pub const IMAGE_FILES: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp", "tga", "gif", "ico", "qoi", "ppm", "pnm", "hdr", "psd", "rcraft", "rcrf", "ora", "dng", "exr",
];

pub const POSITIONS: &[&str] = &["topLeft", "top", "topRight", "left", "center", "right", "bottomLeft", "bottom", "bottomRight"];

/// The size of an image from its header. `None` for a format that this function does not know.
pub fn header_size(name: &str, bytes: &[u8]) -> Option<(u32, u32)> {
    let be = |i: usize| Some(u32::from_be_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    if bytes.starts_with(b"8BPS") {
        return Some((be(18)?, be(14)?));
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    if reader.format().is_none() {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
        reader.set_format(image::ImageFormat::from_path(name).ok()?);
        return reader.into_dimensions().ok();
    }
    reader.into_dimensions().ok()
}

/// Opens a file in `target`. A damaged file gives an error and never ends the program.
pub fn open_into(target: &mut StudioSession, path: &Path) -> Result<Vec<u8>, String> {
    let bytes = target.io.read(path)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
    if bytes.is_empty() {
        return Err("The file is empty".into());
    }
    if let Some((w, h)) = header_size(&name, &bytes) {
        if w == 0 || h == 0 || w > MAX_PIXEL_SIDE || h > MAX_PIXEL_SIDE {
            return Err(format!("The image has {w} x {h} pixels. The largest side is {MAX_PIXEL_SIDE}."));
        }
    }
    let full = target.io.resolve_read(path)?;
    match catch_unwind(AssertUnwindSafe(|| target.open_bytes(&name, &bytes, Some(full)))) {
        Ok(r) => r.map(|()| bytes),
        Err(_) => Err("The file is damaged, and its decoder stopped".into()),
    }
}

/// A new session with the file rules of `s`.
pub fn child_session(s: &StudioSession) -> StudioSession {
    let mut c = StudioSession::new_blank("New", 1, 1, Rgba8::transparent());
    c.io = s.io.clone();
    c
}

/// The flat pixels of an image file.
pub fn load(s: &StudioSession, path: &Path) -> Result<Surface, String> {
    let mut c = child_session(s);
    open_into(&mut c, path)?;
    Ok(c.composite_output())
}

/// The position of a box in an area. `margin` is the distance to the edges.
pub fn place(area: (u32, u32), size: (u32, u32), position: &str, margin: i32) -> Result<(i32, i32), String> {
    let i = POSITIONS.iter().position(|p| *p == position).ok_or_else(|| format!("`position` must be one of {}", POSITIONS.join(", ")))?;
    let at = |area: u32, size: u32, cell: usize| match cell {
        0 => margin,
        1 => (area as i32 - size as i32).div_euclid(2),
        _ => area as i32 - size as i32 - margin,
    };
    Ok((at(area.0, size.0, i % 3), at(area.1, size.1, i / 3)))
}

/// Draws `src` over `dst`.
pub fn draw(dst: &mut Surface, src: &Surface, x: i32, y: i32) {
    for sy in 0..src.h {
        let dy = y as i64 + sy as i64;
        if dy < 0 || dy >= dst.h as i64 {
            continue;
        }
        for sx in 0..src.w {
            let dx = x as i64 + sx as i64;
            if dx < 0 || dx >= dst.w as i64 {
                continue;
            }
            let c = src.get_pixel(sx, sy);
            if c.a > 0 {
                let below = if c.a == 255 { Rgba8::transparent() } else { dst.get_pixel(dx as u32, dy as u32) };
                dst.set_pixel(dx as u32, dy as u32, over(c, below));
            }
        }
    }
}

/// Straight-alpha "over".
fn over(top: Rgba8, below: Rgba8) -> Rgba8 {
    let (ta, ba) = (top.a as u32 * 255, below.a as u32 * (255 - top.a as u32));
    let sum = ta + ba;
    if sum == 0 {
        return Rgba8::transparent();
    }
    let ch = |t: u8, b: u8| ((t as u32 * ta + b as u32 * ba + sum / 2) / sum) as u8;
    Rgba8::new(ch(top.r, below.r), ch(top.g, below.g), ch(top.b, below.b), ((sum + 127) / 255) as u8)
}

/// Draws text on a transparent surface that is as large as the text.
pub fn text(content: &str, font: TypeFont, size_px: f32, color: Rgba8, align: TextAlign) -> Surface {
    // The text engine draws sizes from 6 to 400 pixels. Other sizes come from the resampler.
    let drawn = size_px.clamp(6.0, 400.0);
    let lines = content.split('\n').count().max(1) as f32;
    let longest = content.split('\n').map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    let w = (longest * drawn * 1.3 + drawn * 2.0).ceil().clamp(1.0, 16384.0) as u32;
    let h = (lines * drawn * 1.4 + drawn).ceil().clamp(1.0, 16384.0) as u32;
    let mut px = Surface::new(w, h, Rgba8::transparent());
    let x = match align {
        TextAlign::Left => drawn as i32 / 2,
        TextAlign::Center => w as i32 / 2,
        TextAlign::Right => w as i32 - drawn as i32 / 2,
    };
    let spec =
        TypeLayerSpec { text: content.to_string(), font, size_px: drawn, color, x, y: (drawn * 0.2) as i32, align, ..TypeLayerSpec::default() };
    rasterize_type_layer(&mut px, &spec);
    let b = px.opaque_bounds();
    if b.is_empty() {
        return Surface::new(1, 1, Rgba8::transparent());
    }
    let px = super::output::crop(&px, b.x, b.y, b.w, b.h);
    if (drawn - size_px).abs() < 0.01 {
        return px;
    }
    let k = size_px / drawn;
    resize(&px, (px.w as f32 * k).round().max(1.0) as u32, (px.h as f32 * k).round().max(1.0) as u32)
}

/// Turns a picture. The result is as large as the turned box.
pub fn rotate(src: &Surface, degrees: f32) -> Surface {
    if degrees.rem_euclid(360.0) == 0.0 {
        return src.clone_surface();
    }
    let (sin, cos) = (degrees as f64).to_radians().sin_cos();
    let (w, h) = (src.w as f64, src.h as f64);
    let nw = (w * cos.abs() + h * sin.abs()).ceil().clamp(1.0, 16384.0) as u32;
    let nh = (w * sin.abs() + h * cos.abs()).ceil().clamp(1.0, 16384.0) as u32;
    let mut out = Surface::new(nw, nh, Rgba8::transparent());
    let sample = |x: i64, y: i64| {
        if x < 0 || y < 0 || x >= src.w as i64 || y >= src.h as i64 { Rgba8::transparent() } else { src.get_pixel(x as u32, y as u32) }
    };
    for y in 0..nh {
        for x in 0..nw {
            let (dx, dy) = (x as f64 + 0.5 - nw as f64 / 2.0, y as f64 + 0.5 - nh as f64 / 2.0);
            let sx = dx * cos + dy * sin + w / 2.0 - 0.5;
            let sy = -dx * sin + dy * cos + h / 2.0 - 0.5;
            let (fx, fy) = (sx - sx.floor(), sy - sy.floor());
            let (ix, iy) = (sx.floor() as i64, sy.floor() as i64);
            let mut acc = [0f64; 4];
            for (ox, oy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
                let c = sample(ix + ox, iy + oy);
                let a = c.a as f64 * k;
                acc[0] += c.r as f64 * a;
                acc[1] += c.g as f64 * a;
                acc[2] += c.b as f64 * a;
                acc[3] += a;
            }
            if acc[3] >= 0.5 {
                let ch = |v: f64| (v / acc[3]).round().clamp(0.0, 255.0) as u8;
                out.set_pixel(x, y, Rgba8::new(ch(acc[0]), ch(acc[1]), ch(acc[2]), acc[3].round().min(255.0) as u8));
            }
        }
    }
    out
}

/// A soft black shadow below a picture, a little to the right and down.
pub fn with_shadow(src: &Surface, distance: u32) -> Surface {
    let d = distance.clamp(1, 64);
    let pad = d * 3;
    let (w, h) = (src.w + pad * 2, src.h + pad * 2);
    let mut alpha = vec![0f32; w as usize * h as usize];
    for y in 0..src.h {
        for x in 0..src.w {
            alpha[((y + pad + d) as usize) * w as usize + (x + pad + d) as usize] = src.get_pixel(x, y).a as f32;
        }
    }
    let r = d as i64;
    for horizontal in [true, false, true, false] {
        let (lines, len, step, jump) = if horizontal { (h as usize, w as usize, 1, w as usize) } else { (w as usize, h as usize, w as usize, 1) };
        for line in 0..lines {
            let at = |i: usize| line * jump + i * step;
            let old: Vec<f32> = (0..len).map(|i| alpha[at(i)]).collect();
            let mut sum = 0f32;
            for i in -r..len as i64 + r {
                if let Some(v) = usize::try_from(i + r).ok().and_then(|j| old.get(j)) {
                    sum += v;
                }
                if let Some(v) = usize::try_from(i - r - 1).ok().and_then(|j| old.get(j)) {
                    sum -= v;
                }
                if i >= 0 && (i as usize) < len {
                    alpha[at(i as usize)] = (sum / (2 * r + 1) as f32).max(0.0);
                }
            }
        }
    }
    let mut out = Surface::new(w, h, Rgba8::transparent());
    for (px, a) in out.data.chunks_exact_mut(4).zip(&alpha) {
        px[3] = (a * 0.7).round().clamp(0.0, 255.0) as u8;
    }
    draw(&mut out, src, pad as i32, pad as i32);
    out
}
