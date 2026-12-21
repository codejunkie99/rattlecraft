//! Connects the document with the page layout and the PDF writer.

use std::sync::Arc;

use serde_json::{Value, json};

use super::super::deep::{self, DeepBuffer, NativeBuffer};
use super::icc;
use super::layout::{self, Arrangement, Art, CellFit, ContactOptions, Info, Layout, Page, SheetItem};
use super::marks::{Bars, PageText};
use super::pdf::{self, DateTime, Meta, PdfOptions};
use super::raster::{Ink, Raster, Space, crop_deep, crop_surface, over8, shrink_deep, shrink_surface};
use super::setup::{ColorChoice, Compression, Depth, OutputOptions, PageSetup, PrintArea, Transparency};
use super::shape::{Paint, PxRect};
use crate::rt_core::color::{BitDepth, ColorMode};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::color::to_press_cmyk;
use crate::studio5::compositor::composite_output_deep;

/// Selected pixels have at least this value. It is the value of the selection border.
const SELECTED: u8 = 128;
const MAX_SPOTS: usize = 27;

/// A part of the document that gets a page of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedArea {
    pub name: String,
    pub rect: PxRect,
}

/// How the image goes on the pages.
#[derive(Clone, Debug, PartialEq)]
pub enum Arrange {
    /// One page for each area. An empty list means the print area of the page setup.
    Pages(Vec<NamedArea>),
    /// A poster on many pages.
    Tiles,
    /// Several copies on one page.
    Package { arrangement: Arrangement, gap: f64, fit: CellFit },
}

/// Everything that decides what a print job looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub setup: PageSetup,
    pub options: OutputOptions,
    pub arrange: Arrange,
}

impl Request {
    pub fn page(setup: PageSetup, options: OutputOptions) -> Self {
        Self { setup, options, arrange: Arrange::Pages(Vec::new()) }
    }
}

/// A finished file and its layout.
#[derive(Clone, Debug)]
pub struct Output {
    pub bytes: Vec<u8>,
    pub layout: Layout,
    /// Color space of the pixels, for example `ICC sRGB` or `CMYK`.
    pub color: String,
    pub bits: u8,
    /// True when the file has the press profile as its output intent.
    pub output_intent: bool,
    pub warnings: Vec<String>,
}

impl Output {
    /// The facts that a command returns.
    pub fn summary(&self, setup: &PageSetup) -> Value {
        let mut v = layout_summary(&self.layout, setup);
        v["colorSpace"] = json!(self.color);
        v["bitDepth"] = json!(self.bits);
        v["outputIntent"] = json!(self.output_intent);
        v["warnings"] = json!(self.warnings);
        v
    }
}

/// Page count, sizes and scale of a layout in the unit of the setup.
pub fn layout_summary(l: &Layout, setup: &PageSetup) -> Value {
    let len = |pt: f64| (setup.units.from_pt(pt) * 1e4).round() / 1e4;
    let first = l.pages.first();
    let ppi = first.and_then(|p| p.images.first()).map_or(0.0, |i| i.ppi().0);
    json!({
        "pages": l.pages.len(),
        "units": setup.units.key(),
        "pageWidth": first.map_or(0.0, |p| len(p.w)),
        "pageHeight": first.map_or(0.0, |p| len(p.h)),
        "imageWidth": len(l.image.0),
        "imageHeight": len(l.image.1),
        "scale": (l.scale * 1e4).round() / 100.0,
        "ppi": (ppi * 100.0).round() / 100.0,
        "rows": l.grid.0,
        "columns": l.grid.1,
        "warnings": l.warnings,
    })
}

/// The box around the selected pixels.
pub fn selection_bounds(mask: &Mask8) -> Option<PxRect> {
    let w = mask.w as usize;
    if w == 0 {
        return None;
    }
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for (y, row) in mask.data.chunks_exact(w).enumerate() {
        let Some(first) = row.iter().position(|v| *v >= SELECTED) else { continue };
        let last = row.iter().rposition(|v| *v >= SELECTED).unwrap_or(first);
        found = Some(match found {
            None => (first, y, last, y),
            Some((x0, y0, x1, _)) => (x0.min(first), y0, x1.max(last), y),
        });
    }
    found.map(|(x0, y0, x1, y1)| PxRect::new(x0 as u32, y0 as u32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32))
}

/// The areas of the document that the request prints.
fn areas(session: &StudioSession, r: &Request) -> Result<Vec<NamedArea>, String> {
    let (w, h) = (session.doc.w, session.doc.h);
    if let Arrange::Pages(list) = &r.arrange
        && !list.is_empty()
    {
        if list.len() > layout::MAX_PAGES {
            return Err(format!("The limit is {} pages", layout::MAX_PAGES));
        }
        for a in list {
            let inside = a.rect.x.checked_add(a.rect.w).is_some_and(|v| v <= w) && a.rect.y.checked_add(a.rect.h).is_some_and(|v| v <= h);
            if a.rect.w == 0 || a.rect.h == 0 || !inside {
                return Err(format!("The area \"{}\" is not inside the document of {w} x {h} pixels", a.name));
            }
        }
        return Ok(list.clone());
    }
    let rect = match r.setup.area {
        PrintArea::Document => PxRect::new(0, 0, w, h),
        PrintArea::Selection if !session.doc.has_selection => return Err("Make a selection before you print the selected area".into()),
        PrintArea::Selection => {
            let b = selection_bounds(&session.doc.selection).ok_or("The selection is empty")?;
            let (x, y) = (b.x.min(w - 1), b.y.min(h - 1));
            PxRect::new(x, y, b.w.min(w - x), b.h.min(h - y))
        }
    };
    Ok(vec![NamedArea { name: String::new(), rect }])
}

/// The color space of the output without `Auto`.
pub fn output_color(session: &StudioSession, choice: ColorChoice) -> ColorChoice {
    match (choice, &session.color_mode) {
        (ColorChoice::Auto, ColorMode::Gray | ColorMode::Bitmap) => ColorChoice::Gray,
        (ColorChoice::Auto, ColorMode::Cmyk) => ColorChoice::Cmyk,
        (ColorChoice::Auto, _) => ColorChoice::Profile,
        (c, _) => c,
    }
}

/// The texts for the labels of a page.
pub fn page_text(session: &StudioSession, setup: &PageSetup, name: &str) -> PageText {
    let label = if name.is_empty() { session.title.clone() } else { format!("{} — {name}", session.title) };
    let description = if setup.description_text.trim().is_empty() {
        format!("{}, {} x {} pixels, {} ppi", session.title, session.doc.w, session.doc.h, document_ppi(session))
    } else {
        setup.description_text.clone()
    };
    PageText { label, description }
}

/// The resolution of the document. A document without one uses 72 pixels for each inch.
pub fn document_ppi(session: &StudioSession) -> f64 {
    if session.doc.ppi == 0 { 72.0 } else { session.doc.ppi as f64 }
}

/// The pages of a request without the pixels. This is fast, so a dialog can call it for each
/// change of a value.
pub fn layout(session: &StudioSession, r: &Request) -> Result<Layout, String> {
    let bars = match output_color(session, r.options.color) {
        ColorChoice::Gray => Bars::Gray,
        ColorChoice::Cmyk => Bars::Cmyk,
        _ => Bars::Rgb,
    };
    layout_with(session, r, bars)
}

/// The same as [`layout`] with other color bars.
pub fn layout_with(session: &StudioSession, r: &Request, bars: Bars) -> Result<Layout, String> {
    let areas = areas(session, r)?;
    let ppi = document_ppi(session);
    let art = |a: &NamedArea| Art::new(a.rect.w, a.rect.h, ppi);
    let text = page_text(session, &r.setup, &areas[0].name);
    let info = Info { text: &text, bars };
    match &r.arrange {
        Arrange::Tiles => layout::tiles(&r.setup, &art(&areas[0]), info),
        Arrange::Package { arrangement, gap, fit } => layout::package(&r.setup, &art(&areas[0]), arrangement, *gap, *fit, info),
        Arrange::Pages(_) => {
            let mut out: Option<Layout> = None;
            for (i, a) in areas.iter().enumerate() {
                let text = page_text(session, &r.setup, &a.name);
                let mut one = layout::single(&r.setup, &art(a), Info { text: &text, bars })?;
                for p in &mut one.pages {
                    p.label = a.name.clone();
                    p.images.iter_mut().for_each(|image| image.image = i);
                }
                match &mut out {
                    None => out = Some(one),
                    Some(all) => {
                        all.pages.append(&mut one.pages);
                        for w in one.warnings {
                            if !all.warnings.contains(&w) {
                                all.warnings.push(w);
                            }
                        }
                    }
                }
            }
            out.ok_or_else(|| "The document has no page".into())
        }
    }
}

/// The pixels of one printed area.
enum Pixels {
    Eight(Surface),
    Deep(DeepBuffer),
}

/// The size of image `index` after the limit for the resolution. `None` keeps the size.
fn limited_size(pages: &[Page], index: usize, size: (u32, u32), max_ppi: f64) -> Option<(u32, u32)> {
    if !(max_ppi > 0.0) {
        return None;
    }
    // The largest copy decides, because all copies use the same pixels.
    let lowest = pages.iter().flat_map(|p| &p.images).filter(|i| i.image == index).map(|i| i.ppi());
    let (x, y) = lowest.fold((f64::INFINITY, f64::INFINITY), |a, b| (a.0.min(b.0), a.1.min(b.1)));
    let limit = |n: u32, ppi: f64| if ppi > max_ppi * 1.001 { ((n as f64 * max_ppi / ppi).ceil() as u32).clamp(1, n) } else { n };
    let new = (limit(size.0, x), limit(size.1, y));
    (new != size).then_some(new)
}

/// Colors of shapes and backgrounds as amounts of the four inks.
pub fn press_paints(session: &StudioSession, pages: &mut [Page]) -> Result<(), String> {
    let mut colors: Vec<[u8; 3]> = Vec::new();
    for page in pages.iter() {
        for paint in page.shapes.iter().map(|s| s.paint).chain(page.background.map(|b| b.1)) {
            if let Paint::Color(c) = paint
                && !colors.contains(&c)
            {
                colors.push(c);
            }
        }
    }
    let inks = press_colors(session, &colors)?;
    for page in pages {
        page.repaint(|p| match p {
            Paint::Color(c) => colors.iter().position(|k| *k == c).map_or(p, |i| Paint::Process(inks[i])),
            other => other,
        });
    }
    Ok(())
}

/// The press colors of a list of document colors, from 0 to 1.
pub fn press_colors(session: &StudioSession, colors: &[[u8; 3]]) -> Result<Vec<[f64; 4]>, String> {
    // One row for each part, because a surface has a largest width.
    let mut out = Vec::with_capacity(colors.len());
    for part in colors.chunks(4096) {
        let mut s = Surface::blank(part.len() as u32, 1);
        for (p, c) in s.data.chunks_exact_mut(4).zip(part) {
            p.copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
        let inks = to_press_cmyk(session, &s)?;
        if inks.len() != part.len() * 4 {
            return Err("The color conversion for the press gave a wrong number of pixels".into());
        }
        out.extend(inks.chunks_exact(4).map(|v| std::array::from_fn(|i| v[i] as f64 / 255.0)));
    }
    Ok(out)
}

/// A saved alpha channel that prints with its own ink.
struct Spot {
    ink: Ink,
    /// 255 is full ink.
    amount: Mask8,
}

fn spots(session: &StudioSession, names: &[String]) -> Result<Vec<Spot>, String> {
    if names.len() > MAX_SPOTS {
        return Err(format!("A PDF file can have at most {MAX_SPOTS} spot inks"));
    }
    let mut out: Vec<Spot> = Vec::new();
    for name in names {
        let channel = session.alpha_channels.iter().find(|c| c.name == *name).ok_or_else(|| {
            let known: Vec<&str> = session.alpha_channels.iter().map(|c| c.name.as_str()).collect();
            format!("The document has no saved channel \"{name}\". The saved channels are: {}", known.join(", "))
        })?;
        if (channel.mask.w, channel.mask.h) != (session.doc.w, session.doc.h) {
            return Err(format!("The channel \"{name}\" has another size than the document"));
        }
        if out.iter().any(|s| s.ink.name == *name) || Ink::process().iter().any(|i| i.name == *name) {
            return Err(format!("The ink \"{name}\" is in the list two times"));
        }
        let cmyk = press_colors(session, &[[channel.tint.r, channel.tint.g, channel.tint.b]])?[0];
        out.push(Spot { ink: Ink { name: name.clone(), cmyk }, amount: channel.mask.clone_mask() });
    }
    Ok(out)
}

/// The amount of ink in an area, with the size of the finished pixels.
fn spot_plane(spot: &Spot, area: PxRect, size: (u32, u32)) -> Vec<u8> {
    let mut s = Surface::blank(area.w, area.h);
    for (y, row) in s.data.chunks_exact_mut(area.w as usize * 4).enumerate() {
        let start = (area.y as usize + y) * spot.amount.w as usize + area.x as usize;
        for (p, v) in row.chunks_exact_mut(4).zip(&spot.amount.data[start..start + area.w as usize]) {
            p.copy_from_slice(&[*v, 0, 0, 255]);
        }
    }
    if size != (area.w, area.h) {
        s = shrink_surface(&s, size.0, size.1);
    }
    s.data.iter().step_by(4).copied().collect()
}

/// The inks of a CMYK document. A plate then has the exact values of the document, because no conversion from RGB is
/// necessary. The result is `None` for another color mode, and for a paper with a color.
fn own_inks(session: &StudioSession, paper: Option<[u8; 3]>) -> Result<Option<NativeBuffer>, String> {
    if deep::space_of(session) != deep::Space::Cmyk || paper.is_some_and(|p| p != [255; 3]) {
        return Ok(None);
    }
    deep::flat_native(session)
}

/// Cyan, magenta, yellow and black of a part of the document. On paper, a transparent pixel has less ink.
fn part_of_inks(n: &NativeBuffer, area: PxRect, on_paper: bool) -> Option<Vec<u8>> {
    if area.x + area.w > n.w || area.y + area.h > n.h {
        return None;
    }
    let planes: [Vec<u8>; 5] = std::array::from_fn(|c| n.plane_u8(c));
    let mut out = Vec::with_capacity(area.w as usize * area.h as usize * 4);
    for y in area.y..area.y + area.h {
        for x in area.x..area.x + area.w {
            let i = y as usize * n.w as usize + x as usize;
            let a = if on_paper { planes[4][i] as u32 } else { 255 };
            out.extend((0..4).map(|c| ((planes[c][i] as u32 * a + 127) / 255) as u8));
        }
    }
    Some(out)
}

/// The pixels of one area as inks: cyan, magenta, yellow, black and the spot inks.
/// `paper` is the color behind transparent pixels. Without it, the colors ignore the opacity.
/// `own` has the four process inks if the document has them.
fn ink_pixels(session: &StudioSession, s: &Surface, paper: Option<[u8; 3]>, own: Option<Vec<u8>>, planes: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let on = |f: &dyn Fn(&[u8]) -> [u8; 3]| {
        let mut out = s.clone_surface();
        out.data.chunks_exact_mut(4).for_each(|p| {
            let c = f(p);
            p.copy_from_slice(&[c[0], c[1], c[2], 255]);
        });
        out
    };
    let cmyk = match (own, paper) {
        (Some(own), _) => own,
        (None, Some([255, 255, 255])) => to_press_cmyk(session, s)?,
        (None, Some(under)) => to_press_cmyk(session, &on(&|p| over8(p, under)))?,
        (None, None) => to_press_cmyk(session, &on(&|p| [p[0], p[1], p[2]]))?,
    };
    if cmyk.len() != s.w as usize * s.h as usize * 4 {
        return Err("The color conversion for the press gave a wrong number of pixels".into());
    }
    if planes.is_empty() {
        return Ok(cmyk);
    }
    let mut out = Vec::with_capacity(cmyk.len() / 4 * (4 + planes.len()));
    for (i, p) in cmyk.chunks_exact(4).enumerate() {
        out.extend_from_slice(p);
        out.extend(planes.iter().map(|plane| plane[i]));
    }
    Ok(out)
}

/// The flat document as inks, for separations and ink measurements.
pub struct InkImage {
    pub w: u32,
    pub h: u32,
    /// The process inks and the spot inks. The data has one byte for each ink.
    pub inks: Vec<Ink>,
    pub data: Vec<u8>,
}

/// Converts the print area of a request to inks.
pub fn ink_image(session: &StudioSession, r: &Request) -> Result<InkImage, String> {
    let area = areas(session, r)?.remove(0).rect;
    let spots = spots(session, &r.options.spot_channels)?;
    let flat = session.composite_output();
    let s = if (area.w, area.h) == (flat.w, flat.h) { flat } else { crop_surface(&flat, area) };
    let planes: Vec<Vec<u8>> = spots.iter().map(|p| spot_plane(p, area, (area.w, area.h))).collect();
    let paper = Some(r.setup.background);
    let own = own_inks(session, paper)?.and_then(|n| part_of_inks(&n, area, true));
    let data = ink_pixels(session, &s, paper, own, &planes)?;
    let inks = Ink::process().into_iter().chain(spots.into_iter().map(|s| s.ink)).collect();
    Ok(InkImage { w: s.w, h: s.h, inks, data })
}

/// Makes a PDF file from the document.
pub fn pdf(session: &StudioSession, r: &Request, created: Option<DateTime>) -> Result<Output, String> {
    let mut layout = layout(session, r)?;
    let areas = areas(session, r)?;
    let o = &r.options;
    let color = output_color(session, o.color);
    let mut warnings = layout.warnings.clone();
    let spots = spots(session, &o.spot_channels)?;
    if !spots.is_empty() && color != ColorChoice::Cmyk {
        return Err("Spot channels need the color space `cmyk`".into());
    }
    // A CMYK conversion and JPEG have 8 bits.
    let more_bits = o.depth == Depth::Sixteen || (o.depth == Depth::Auto && session.bit_depth != BitDepth::U8);
    let deep = more_bits && color != ColorChoice::Cmyk && o.compression == Compression::Flate;
    if o.depth == Depth::Sixteen && !deep {
        warnings.push("CMYK colors and JPEG compression have 8 bits for each channel. The file has 8 bits".into());
    }
    let paper = (o.transparency == Transparency::Flatten).then_some(r.setup.background);

    let mut whole = if deep { Pixels::Deep(composite_output_deep(session)) } else { Pixels::Eight(session.composite_output()) };
    let (w, h) = match &whole {
        Pixels::Eight(s) => (s.w, s.h),
        Pixels::Deep(d) => (d.w, d.h),
    };
    let native = if color == ColorChoice::Cmyk { own_inks(session, paper)? } else { None };
    let mut parts: Vec<(Pixels, Option<Vec<u8>>)> = Vec::with_capacity(areas.len());
    for (i, area) in areas.iter().enumerate() {
        let a = area.rect;
        if a.x + a.w > w || a.y + a.h > h {
            return Err("The flat image has another size than the document".into());
        }
        let limited = limited_size(&layout.pages, i, (a.w, a.h), o.max_ppi);
        let full = (a.w, a.h) == (w, h);
        let mut px = match &mut whole {
            // The only page can take the pixels. More pages need a copy.
            Pixels::Eight(s) if full && areas.len() == 1 => Pixels::Eight(std::mem::replace(s, Surface::blank(1, 1))),
            Pixels::Eight(s) => Pixels::Eight(crop_surface(s, a)),
            Pixels::Deep(d) if full => Pixels::Deep(d.clone()),
            Pixels::Deep(d) => Pixels::Deep(crop_deep(d, a)),
        };
        if let Some((nw, nh)) = limited {
            px = match px {
                Pixels::Eight(s) => Pixels::Eight(shrink_surface(&s, nw, nh)),
                Pixels::Deep(d) => Pixels::Deep(shrink_deep(&d, nw, nh)),
            };
            for p in layout.pages.iter_mut().flat_map(|p| &mut p.images).filter(|p| p.image == i) {
                p.src = PxRect::new(0, 0, nw, nh);
                p.full = (nw, nh);
            }
        }
        let size = limited.unwrap_or((a.w, a.h));
        let inks = match (&px, color) {
            (Pixels::Eight(s), ColorChoice::Cmyk) => {
                let planes: Vec<Vec<u8>> = spots.iter().map(|p| spot_plane(p, a, size)).collect();
                // A smaller image needs a new calculation of its pixels.
                let own = native.as_ref().filter(|_| limited.is_none()).and_then(|n| part_of_inks(n, a, paper.is_some()));
                Some(ink_pixels(session, s, paper, own, &planes)?)
            }
            _ => None,
        };
        parts.push((px, inks));
    }
    let press = (color == ColorChoice::Cmyk).then_some(session.v5.color.press_profile.as_ref()).flatten();
    let mut space = match color {
        ColorChoice::Gray => Space::Gray,
        ColorChoice::Rgb => Space::Rgb,
        ColorChoice::Cmyk if spots.is_empty() => Space::Cmyk,
        ColorChoice::Cmyk => Space::Inks(spots.iter().map(|s| s.ink.clone()).collect()),
        ColorChoice::Profile | ColorChoice::Auto => Space::Icc(document_profile(session, &mut warnings)),
    };
    if color == ColorChoice::Cmyk {
        press_paints(session, &mut layout.pages)?;
    }
    let linear = crate::studio5::deep::is_linear(session.bit_depth);
    let rasters: Vec<Raster> = parts
        .iter()
        .map(|(px, inks)| match (px, inks) {
            (Pixels::Eight(s), Some(data)) => {
                let raster = Raster::from_inks(s.w, s.h, space.clone(), data);
                if paper.is_none() { raster.with_alpha_of(s) } else { raster }
            }
            (Pixels::Eight(s), None) => Raster::from_surface(s, space.clone(), paper),
            (Pixels::Deep(d), _) => Raster::from_deep(d, linear, space.clone(), paper),
        })
        .collect();
    let output_intent = match press {
        Some(p) if o.output_intent => match icc::inspect(p) {
            Some(i) if &i.class == b"prtr" && &i.space == b"CMYK" => Some(p.to_vec()),
            _ => {
                warnings.push("The press profile is not a CMYK printer profile. The file has no output intent".into());
                None
            }
        },
        _ => None,
    };
    let color = match &space {
        Space::Gray => "Gray".to_string(),
        Space::Rgb => "RGB".into(),
        Space::Cmyk => "CMYK".into(),
        Space::Inks(s) => format!("CMYK and {}", s.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", ")),
        Space::Icc(p) => format!("ICC {}", icc::inspect(p).map_or(String::new(), |i| i.description)).trim_end().into(),
    };
    if matches!(space, Space::Inks(_)) {
        // The shapes use only the process inks.
        space = Space::Cmyk;
    }
    let options = PdfOptions {
        meta: meta(o, &session.title, created),
        compression: o.compression,
        quality: o.quality,
        space,
        output_intent,
    };
    let bytes = pdf::write(&layout.pages, &rasters, &options)?;
    Ok(Output { bytes, layout, color, bits: if deep { 16 } else { 8 }, output_intent: options.output_intent.is_some(), warnings })
}

pub fn meta(o: &OutputOptions, title: &str, created: Option<DateTime>) -> Meta {
    Meta {
        title: if o.title.is_empty() { title.to_string() } else { o.title.clone() },
        author: o.author.clone(),
        subject: o.subject.clone(),
        keywords: o.keywords.clone(),
        created,
    }
}

/// The ICC profile for RGB pixels. A document without a profile is sRGB.
fn document_profile(session: &StudioSession, warnings: &mut Vec<String>) -> Arc<Vec<u8>> {
    match &session.v5.color.document_profile {
        Some(p) if icc::inspect(p).is_some_and(|i| &i.space == b"RGB ") => p.clone(),
        Some(_) => {
            warnings.push("The document profile is not an RGB profile. The file has the sRGB profile".into());
            Arc::new(icc::srgb().to_vec())
        }
        None => Arc::new(icc::srgb().to_vec()),
    }
}

/// Makes a contact sheet from images of any size, for example from the files in a folder.
/// The colors of the images are sRGB. Each image gets at most `max_ppi` pixels for each inch.
pub fn contact_sheet(
    setup: &PageSetup,
    images: &[(String, &Surface)],
    contact: &ContactOptions,
    options: &OutputOptions,
    created: Option<DateTime>,
) -> Result<Output, String> {
    let items: Vec<SheetItem> = images.iter().map(|(caption, s)| SheetItem { caption: caption.clone(), w: s.w, h: s.h }).collect();
    let mut layout = layout::contact_sheet(setup, &items, contact)?;
    let max_ppi = if options.max_ppi > 0.0 { options.max_ppi } else { 300.0 };
    let mut small: Vec<Option<Surface>> = Vec::with_capacity(images.len());
    for (i, (_, s)) in images.iter().enumerate() {
        // Each image is on one page only.
        let page = i / (contact.rows as usize * contact.columns as usize).max(1);
        let page = layout.pages.get_mut(page).ok_or("The contact sheet has too few pages")?;
        let size = limited_size(std::slice::from_ref(page), i, (s.w, s.h), max_ppi);
        if let Some((w, h)) = size {
            for p in page.images.iter_mut().filter(|p| p.image == i) {
                p.src = PxRect::new(0, 0, w, h);
                p.full = (w, h);
            }
        }
        small.push(size.map(|(w, h)| shrink_surface(s, w, h)));
    }
    let space = Space::Icc(Arc::new(icc::srgb().to_vec()));
    let rasters: Vec<Raster> = small
        .iter()
        .zip(images)
        .map(|(small, (_, s))| Raster::from_surface(small.as_ref().unwrap_or(s), space.clone(), Some(setup.background)))
        .collect();
    let o = PdfOptions {
        meta: meta(options, &contact.title, created),
        compression: options.compression,
        quality: options.quality,
        space,
        output_intent: None,
    };
    let bytes = pdf::write(&layout.pages, &rasters, &o)?;
    let warnings = layout.warnings.clone();
    Ok(Output { bytes, layout, color: "ICC sRGB".into(), bits: 8, output_intent: false, warnings })
}

/// The images for [`super::preview::draw`]: one surface for each `Placed::image`.
pub fn preview_images(session: &StudioSession, r: &Request) -> Result<Vec<Surface>, String> {
    let flat = session.composite_output();
    let list = areas(session, r)?;
    if let [one] = &list[..]
        && (one.rect.w, one.rect.h) == (flat.w, flat.h)
    {
        return Ok(vec![flat]);
    }
    Ok(list.iter().map(|a| crop_surface(&flat, a.rect)).collect())
}

/// One page for each ink, with the marks and the label of the plate. `pixels` is the size of
/// the plate images. `inch` is the size of these images on the paper in inches.
pub fn plate_pages(
    session: &StudioSession,
    r: &Request,
    inks: &[(usize, Ink, String)],
    pixels: (u32, u32),
    inch: (f64, f64),
) -> Result<Vec<Page>, String> {
    let area = areas(session, r)?.remove(0);
    let art = Art::new(area.rect.w, area.rect.h, document_ppi(session));
    let mut pages = Vec::with_capacity(inks.len());
    for (n, (channel, ink, label)) in inks.iter().enumerate() {
        let text = page_text(session, &r.setup, label);
        let mut one = layout::single(&r.setup, &art, Info { text: &text, bars: Bars::Plate })?;
        press_paints(session, &mut one.pages)?;
        for mut p in one.pages {
            p.repaint(|paint| match paint {
                Paint::Process(v) => Paint::Registration(v.get(*channel).copied().unwrap_or(0.0)),
                other => other,
            });
            for i in &mut p.images {
                i.image = n;
                i.full = pixels;
                i.src = PxRect::new(0, 0, pixels.0, pixels.1);
                (i.dst.w, i.dst.h) = (inch.0 * 72.0, inch.1 * 72.0);
            }
            p.label = ink.name.clone();
            p.ink = Some(ink.clone());
            pages.push(p);
        }
    }
    Ok(pages)
}
