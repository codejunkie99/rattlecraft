//! Connects the warps to a document: lock checks, selection, layer mask, high-precision
//! pixels, layer size and one undo step.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::field::Field;
use super::geom::IRect;
use super::sampler::{DeepTexture, Edge, Image, MAX_SIDE, MaskTexture, Rgba8Texture, Texture};
use crate::rt_core::color::PixelFormat;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::{self, DeepBuffer};

/// A warp that can draw any image.
pub trait Warp: Sync {
    /// The output pixels that can show a part of the source rectangle `src`.
    fn bounds(&self, src: &IRect) -> IRect;
    fn render<T: Texture>(&self, tex: &T, region: IRect) -> Image<T::Px>;
}

impl Warp for Field {
    fn bounds(&self, src: &IRect) -> IRect {
        Field::bounds(self, src)
    }

    fn render<T: Texture>(&self, tex: &T, region: IRect) -> Image<T::Px> {
        Field::render(self, tex, region)
    }
}

/// How a selection limits a warp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionMode {
    /// The warped image is visible only inside the selection. Liquify uses it.
    Blend,
    /// The selected pixels move and the selection moves with them.
    Float,
}

/// The active layer after all checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub index: usize,
    pub id: u32,
    /// The area of the layer pixels in the document.
    pub rect: IRect,
    pub canvas: IRect,
    /// The layer locks its transparent pixels, so the alpha values must not change.
    pub keep_alpha: bool,
}

impl Target {
    /// Finds the active layer and checks that a warp can change it. `moves` is true for a
    /// warp that can move the complete layer. `rasterize` permits the conversion of a text
    /// layer to pixels.
    pub fn find(session: &StudioSession, moves: bool, rasterize: bool) -> Result<Target, String> {
        let t = Self::find_any(session, moves, rasterize)?;
        if session.doc.layers[t.index].kind == LayerKind::SmartObject {
            return Err("The active layer is a Smart Object. Rasterize the layer before you warp its pixels.".into());
        }
        Ok(t)
    }

    /// The same as [`Self::find`], but the layer can be a smart object. The caller must not change its pixels.
    pub fn find_any(session: &StudioSession, moves: bool, rasterize: bool) -> Result<Target, String> {
        let index = session.active_layer_idx();
        let l = session.doc.layers.get(index).ok_or("The document has no layer")?;
        if !l.has_pixels {
            return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
        }
        if l.flags.locked_all || l.flags.locked_pixels {
            return Err("The active layer is locked".into());
        }
        if moves && l.flags.locked_position {
            return Err("The position of the active layer is locked".into());
        }
        match l.kind {
            LayerKind::Text if !rasterize => {
                return Err("The active layer is a text layer. Set `rasterize` to true to convert it to pixels.".into());
            }
            _ => {}
        }
        if l.pixels.data.len() != l.pixels.w as usize * l.pixels.h as usize * 4 || l.pixels.w == 0 || l.pixels.h == 0 {
            return Err("The pixels of the active layer are damaged".into());
        }
        Ok(Target {
            index,
            id: l.id,
            rect: IRect::from_size(l.offset_x, l.offset_y, l.pixels.w, l.pixels.h),
            canvas: IRect::from_size(0, 0, session.doc.w, session.doc.h),
            keep_alpha: l.flags.alpha_lock,
        })
    }

    /// The area for the new pixels: the old layer and the content, not too far from the
    /// document. The area never becomes smaller than the old layer.
    fn grown(&self, content: &IRect) -> IRect {
        let far = self.canvas.w().max(self.canvas.h()).min(MAX_SIDE) as i32;
        let near = self.canvas.expand(far).union(&self.rect);
        let r = self.rect.union(&content.intersect(&near));
        // A side longer than the limit keeps its old range on this axis.
        let (x0, x1) = if r.w() <= MAX_SIDE { (r.x0, r.x1) } else { (self.rect.x0, self.rect.x1) };
        let (y0, y1) = if r.h() <= MAX_SIDE { (r.y0, r.y1) } else { (self.rect.y0, self.rect.y1) };
        IRect::new(x0, y0, x1, y1)
    }
}

/// A pixel format that the functions in this file can mix.
pub trait Pixel: Copy + Default + PartialEq + Send + Sync {
    /// Straight color, and alpha from 0 to 1.
    fn load(self) -> [f32; 4];
    fn store(v: [f32; 4]) -> Self;
}

impl Pixel for [u8; 4] {
    fn load(self) -> [f32; 4] {
        [self[0] as f32, self[1] as f32, self[2] as f32, self[3] as f32 / 255.0]
    }

    fn store(v: [f32; 4]) -> Self {
        [(v[0] + 0.5) as u8, (v[1] + 0.5) as u8, (v[2] + 0.5) as u8, (v[3] * 255.0 + 0.5) as u8]
    }
}

impl Pixel for [f32; 4] {
    fn load(self) -> [f32; 4] {
        self
    }

    fn store(v: [f32; 4]) -> Self {
        v
    }
}

/// Mixes two pixels. 0 gives `a` and 1 gives `b`.
pub fn mix<P: Pixel>(a: P, b: P, t: f32) -> P {
    if t <= 0.0 || a == b {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (x, y) = (a.load(), b.load());
    weighted(x, x[3] * (1.0 - t), y, y[3] * t)
}

fn weighted<P: Pixel>(x: [f32; 4], wx: f32, y: [f32; 4], wy: f32) -> P {
    let sum = wx + wy;
    if sum <= 0.0 {
        return P::default();
    }
    let c = |k: usize| (x[k] * wx + y[k] * wy) / sum;
    P::store([c(0), c(1), c(2), sum.min(1.0)])
}

/// Puts moved pixels on the pixels that stayed. At a soft edge of the selection the two parts
/// of one pixel add up to the old pixel, so a warp without movement gives no seam.
fn float_over<P: Pixel>(top: P, base: P) -> P {
    let (x, y) = (top.load(), base.load());
    if x[3] <= 0.0 {
        return base;
    }
    if y[3] <= 0.0 || x[3] >= 1.0 {
        return top;
    }
    weighted(x, x[3], y, y[3].min(1.0 - x[3]))
}

fn with_alpha<P: Pixel>(p: P, k: f32) -> P {
    if k >= 1.0 {
        return p;
    }
    let v = p.load();
    P::store([v[0], v[1], v[2], v[3] * k])
}

fn selected(m: &Mask8, x: i32, y: i32) -> f32 {
    if x < 0 || y < 0 || x as u32 >= m.w || y as u32 >= m.h {
        return 0.0;
    }
    m.data.get(y as usize * m.w as usize + x as usize).map_or(0.0, |v| *v as f32 / 255.0)
}

fn for_rows<P: Send>(px: &mut [P], rect: IRect, f: impl Fn(i32, &mut [P]) + Sync) {
    px.par_chunks_mut(rect.w().max(1) as usize).with_min_len(16).enumerate().for_each(|(y, row)| f(rect.y0 + y as i32, row));
}

/// Calculates the new pixels inside `region`. `render` warps the pixels in the argument, or
/// the layer itself for `None`.
fn new_pixels<P: Pixel>(old: &[P], t: &Target, selection: Option<(&Mask8, SelectionMode)>, render: impl Fn(Option<Vec<P>>) -> Image<P>) -> Image<P> {
    let rect = t.rect;
    let old_at = |x: i32, y: i32| -> P {
        if rect.contains(x, y) { old[(y - rect.y0) as usize * rect.w() as usize + (x - rect.x0) as usize] } else { P::default() }
    };
    let mut out = match selection {
        Some((sel, SelectionMode::Float)) => {
            let mut part = old.to_vec();
            for_rows(&mut part, rect, |y, row| {
                for (x, p) in row.iter_mut().enumerate() {
                    *p = with_alpha(*p, selected(sel, rect.x0 + x as i32, y));
                }
            });
            let mut img = render(Some(part));
            let r = img.rect;
            for_rows(&mut img.px, r, |y, row| {
                for (x, p) in row.iter_mut().enumerate() {
                    let x = r.x0 + x as i32;
                    *p = float_over(*p, with_alpha(old_at(x, y), 1.0 - selected(sel, x, y)));
                }
            });
            img
        }
        Some((sel, SelectionMode::Blend)) => {
            let mut img = render(None);
            let r = img.rect;
            for_rows(&mut img.px, r, |y, row| {
                for (x, p) in row.iter_mut().enumerate() {
                    let x = r.x0 + x as i32;
                    *p = mix(old_at(x, y), *p, selected(sel, x, y));
                }
            });
            img
        }
        None => render(None),
    };
    if t.keep_alpha {
        let r = out.rect;
        for_rows(&mut out.px, r, |y, row| {
            for (x, p) in row.iter_mut().enumerate() {
                let before = old_at(r.x0 + x as i32, y);
                let (a, b) = (before.load(), p.load());
                *p = if b[3] > 0.0 { P::store([b[0], b[1], b[2], a[3]]) } else { before };
            }
        });
    }
    out
}

/// The smallest rectangle around the pixels that are not transparent.
fn visible<P: Pixel>(img: &Image<P>) -> IRect {
    let r = img.rect;
    if r.is_empty() {
        return IRect::EMPTY;
    }
    let w = r.w() as usize;
    img.px
        .par_chunks(w)
        .enumerate()
        .filter_map(|(y, row)| {
            let a = row.iter().position(|p| p.load()[3] > 0.0)?;
            let b = row.iter().rposition(|p| p.load()[3] > 0.0)?;
            let y = r.y0 + y as i32;
            Some(IRect::new(r.x0 + a as i32, y, r.x0 + b as i32 + 1, y + 1))
        })
        .reduce(|| IRect::EMPTY, |a, b| a.union(&b))
}

/// The value that most pixels at the border of a mask have. A warp uses it for the areas
/// that no part of the old mask covers.
fn border_value(m: &Mask8) -> u8 {
    let (w, h) = (m.w as usize, m.h as usize);
    let mut counts = [0u32; 256];
    for (i, v) in m.data.iter().enumerate() {
        let (x, y) = (i % w, i / w);
        if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
            counts[*v as usize] += 1;
        }
    }
    (0..=255u8).max_by_key(|v| counts[*v as usize]).unwrap_or(255)
}

fn warped_mask<W: Warp>(warp: &W, m: &Mask8, outside: u8, edge: Edge) -> Mask8 {
    let rect = IRect::from_size(0, 0, m.w, m.h);
    let img = warp.render(&MaskTexture::new(m, edge), rect);
    // The first value is already multiplied by the coverage in the second value.
    let data = img.px.par_iter().map(|p| (p[0] as u32 + ((255 - p[1] as u32) * outside as u32 + 127) / 255).min(255) as u8).collect();
    Mask8 { w: m.w, h: m.h, data }
}

fn mask_is_valid(m: &Mask8) -> bool {
    m.w > 0 && m.h > 0 && m.data.len() == m.w as usize * m.h as usize
}

/// Warps the active layer and makes one undo step.
///
/// A linked layer mask gets the same warp. The layer becomes larger where the content needs
/// it. If an error occurs, the document does not change.
pub fn apply<W: Warp>(
    session: &mut StudioSession,
    label: &str,
    t: &Target,
    warp: &W,
    edge: Edge,
    mode: SelectionMode,
    link_mask: bool,
) -> Result<Value, String> {
    let layer = session.doc.layers.get(t.index).filter(|l| l.id == t.id).ok_or("The layer does not exist")?;
    let sel = Some(&session.doc.selection).filter(|m| session.doc.has_selection && mask_is_valid(m));
    let region = if t.keep_alpha { t.rect } else { t.grown(&warp.bounds(&t.rect)) };
    let old = layer.pixels.data.as_chunks::<4>().0;
    let selection = sel.map(|m| (m, mode));
    let surface = |data: Vec<[u8; 4]>| Surface { w: t.rect.w(), h: t.rect.h(), fmt: PixelFormat::rgba8(), data: data.into_flattened() };
    let img = new_pixels(old, t, selection, |part| match part {
        Some(data) => warp.render(&Rgba8Texture::new(&surface(data), t.rect.x0, t.rect.y0, edge), region),
        None => warp.render(&Rgba8Texture::new(&layer.pixels, t.rect.x0, t.rect.y0, edge), region),
    });
    // The estimate of the area can be too large.
    let rect = t.rect.union(&visible(&img));
    // In a document with 16 or 32 bits, this gives the float pixels of each layer, also of a
    // layer that has only 8-bit values at this time. The warp makes new values between them.
    let deep = deep::resolve(session, t.id);
    let new_deep = deep.as_ref().filter(|d| d.w == t.rect.w() && d.h == t.rect.h() && d.rgba.len() == old.len() * 4).map(|d| {
        let buffer = |data: Vec<[f32; 4]>| DeepBuffer { w: d.w, h: d.h, rgba: std::sync::Arc::new(data.into_flattened()) };
        new_pixels(d.rgba.as_chunks::<4>().0, t, selection, |part| match part {
            Some(data) => warp.render(&DeepTexture::new(&buffer(data), t.rect.x0, t.rect.y0, edge), region),
            None => warp.render(&DeepTexture::new(d, t.rect.x0, t.rect.y0, edge), region),
        })
        .crop(rect)
        .into_deep()
    });
    let floats = sel.is_some() && mode == SelectionMode::Float;
    let mask = (layer.has_mask && link_mask && !floats && mask_is_valid(&layer.mask)).then(|| {
        let mut m = warped_mask(warp, &layer.mask, border_value(&layer.mask), Edge::Clamp);
        if let Some(s) = sel {
            for (i, v) in m.data.iter_mut().enumerate() {
                let k = selected(s, (i % m.w as usize) as i32, (i / m.w as usize) as i32);
                *v = (layer.mask.data[i] as f32 * (1.0 - k) + *v as f32 * k + 0.5) as u8;
            }
        }
        m
    });
    let moved_selection = sel.filter(|_| floats).map(|s| warped_mask(warp, s, 0, Edge::Transparent));

    session.push_history(label);
    let (mask_warped, selection_warped) = (mask.is_some(), moved_selection.is_some());
    match new_deep {
        // This also writes the 8-bit image of the layer. The old image is still in the layer,
        // so the ink values of the pixels that do not change stay exact.
        Some(d) => deep::store(session, t.id, d)?,
        None => {
            session.v5.deep.layers.remove(&t.id);
            session.doc.layers[t.index].pixels = if rect == img.rect { img } else { img.crop(rect) }.into_surface();
        }
    }
    // The old high dynamic range copy does not agree with the new pixels.
    session.hdr_buffers.remove(&t.id);
    let l = &mut session.doc.layers[t.index];
    (l.offset_x, l.offset_y) = (rect.x0, rect.y0);
    if let Some(m) = mask {
        l.mask = m;
    }
    let rasterized = l.kind == LayerKind::Text;
    if rasterized {
        l.kind = LayerKind::Raster;
        session.type_specs.remove(&t.id);
    }
    if let Some(s) = moved_selection {
        session.doc.selection = s;
    }
    session.dirty = true;
    Ok(json!({
        "layer": t.id, "x": rect.x0, "y": rect.y0, "w": rect.w(), "h": rect.h(),
        "maskWarped": mask_warped, "selectionWarped": selection_warped, "rasterized": rasterized,
    }))
}
