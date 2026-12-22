//! Input images of the commands that join several photos: layers of the document or files.

use serde_json::Value;

use super::color::Transfer;
use super::commands::is_linear;
use super::develop::Frame;
use super::exif::{Exif, read_exif};
use super::plane::Plane;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// More images than this need too much memory.
const MAX_IMAGES: usize = 64;

pub struct Input {
    pub name: String,
    /// Linear working light.
    pub frame: Frame,
    pub exif: Exif,
    /// The layer of the image and its place in the document.
    pub layer: Option<u32>,
    pub offset: (i32, i32),
}

impl Input {
    /// The luminance for the registration. It has the sRGB transfer curve.
    pub fn luminance(&self) -> Plane {
        self.frame.encoded_luminance()
    }
}

/// Reads the images. `paths` lists files and `layers` lists layer ids. Without them, the
/// command uses all visible pixel layers of the document.
pub fn inputs(session: &StudioSession, params: &Value, least: usize) -> Result<Vec<Input>, String> {
    let q = Params(params);
    let mut out = Vec::new();
    if let Some(list) = q.array("paths")? {
        if list.len() > MAX_IMAGES {
            return Err(format!("`paths` can have {MAX_IMAGES} files"));
        }
        for p in list {
            let path = p.as_str().ok_or("`paths` must contain file names")?;
            let bytes = session.io.read(path)?;
            let img = image::load_from_memory(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let name = std::path::Path::new(path).file_stem().map_or_else(|| path.to_string(), |s| s.to_string_lossy().into_owned());
            out.push(Input { name, frame: image_frame(&img)?, exif: read_exif(&bytes), layer: None, offset: (0, 0) });
        }
    } else {
        let ids = match q.array("layers")? {
            None => None,
            Some(a) => Some(a.iter().map(|v| v.as_u64().map(|v| v as u32).ok_or("`layers` must contain layer ids")).collect::<Result<Vec<_>, _>>()?),
        };
        for l in &session.doc.layers {
            let wanted = match &ids {
                Some(ids) => ids.contains(&l.id),
                None => l.flags.visible && l.kind == LayerKind::Raster,
            };
            if !wanted || !l.has_pixels || l.pixels.w == 0 || l.pixels.h == 0 {
                continue;
            }
            let deep = session.v5.deep.layers.get(&l.id).filter(|d| (d.w, d.h) == (l.pixels.w, l.pixels.h));
            let frame = match deep {
                Some(d) => Frame::from_deep(d, is_linear(session)),
                None => Frame::from_surface(&l.pixels),
            };
            // An empty layer, for example the first layer of a new document, is not a photo.
            if frame.alpha.as_ref().is_some_and(|a| a.data.iter().all(|v| *v == 0.0)) {
                continue;
            }
            out.push(Input {
                name: String::from_utf8_lossy(&l.name).into_owned(),
                frame,
                exif: Exif::default(),
                layer: Some(l.id),
                offset: (l.offset_x, l.offset_y),
            });
        }
        if out.len() > MAX_IMAGES {
            return Err(format!("The command can use {MAX_IMAGES} layers"));
        }
        if let Some(ids) = ids
            && ids.len() != out.len()
        {
            return Err("`layers` contains an id without pixels".into());
        }
    }
    if out.len() < least {
        return Err(format!("The command needs at least {least} images. Give `paths` or show more pixel layers. Found: {}", out.len()));
    }
    Ok(out)
}

/// Converts a decoded file with 8 or 16 bits per channel to linear light.
fn image_frame(img: &image::DynamicImage) -> Result<Frame, String> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w as u64 * h as u64 > 400_000_000 {
        return Err(format!("The image size {w} x {h} is not supported"));
    }
    if matches!(img.color(), image::ColorType::Rgb16 | image::ColorType::Rgba16 | image::ColorType::L16 | image::ColorType::La16) {
        let v: Vec<f32> = img.to_rgba16().into_raw().into_iter().map(|v| v as f32 / 65535.0).collect();
        let d = crate::studio5::deep::DeepBuffer { w, h, rgba: std::sync::Arc::new(v) };
        return Ok(Frame::from_deep(&d, false));
    }
    let mut s = Surface::blank(w, h);
    s.data = img.to_rgba8().into_raw();
    Ok(Frame::from_surface(&s))
}

/// Linear working light to encoded sRGB inside the display range.
pub fn encode_frame(f: &Frame) -> Frame {
    use super::color::{SPACES, mul3};
    use super::develop::color::fit_gamut;
    use super::warp::rows_of;
    use rayon::prelude::*;
    let t = Transfer::get();
    let mut out = f.clone();
    rows_of(&mut out.rgb).into_par_iter().for_each(|[r, g, b]| {
        for ((r, g), b) in r.iter_mut().zip(g.iter_mut()).zip(b.iter_mut()) {
            let v = mul3(&SPACES.work_to_srgb, [*r, *g, *b]);
            let (x, y, z) = fit_gamut(v[0], v[1], v[2]);
            (*r, *g, *b) = (t.encode(x), t.encode(y), t.encode(z));
        }
    });
    out
}
