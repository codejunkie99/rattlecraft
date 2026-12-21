//! Writes pages with images and vector shapes as a PDF 1.7 file.
//!
//! The file has a classic cross-reference table and no fonts. Page coordinates become PDF
//! coordinates in [`Frame`]: the y axis goes up, a mirrored page is mirrored, and a page
//! that is larger than 200 inches uses a larger user unit.

use std::collections::HashMap;
use std::fmt::Write as _;

use rayon::prelude::*;

use super::super::outline::Seg;
use super::icc;
use super::jpeg;
use super::layout::{Page, Placed};
use super::raster::{Ink, Raster, Space};
use super::setup::Compression;
use super::shape::{Paint, PxRect, Rect, Shape, Style, rect_outline};
use super::stream::{RowFilter, Rows, zlib, zlib_rows};
use crate::rt_core::color::rgb_to_cmyk;

/// The largest page side in user units.
const MAX_UNITS: f64 = 14400.0;
const PRODUCER: &str = "RattleCraft Studio";

/// A date and time in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl DateTime {
    /// `seconds` counts from the start of 1970.
    pub fn from_unix(seconds: u64) -> Self {
        // The year starts in March, so the leap day is the last day of a year.
        let days = (seconds / 86400) as i64 + 719_468;
        let era = days / 146_097;
        let of_era = days % 146_097;
        let year = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let m = (5 * of_year + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 } as u32;
        let rest = (seconds % 86400) as u32;
        Self {
            year: year + era * 400 + (month <= 2) as i64,
            month,
            day: (of_year - (153 * m + 2) / 5 + 1) as u32,
            hour: rest / 3600,
            minute: rest / 60 % 60,
            second: rest % 60,
        }
    }

    pub fn now() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Self::from_unix(t.map_or(0, |d| d.as_secs()))
    }

    fn pdf(&self) -> String {
        let Self { year, month, day, hour, minute, second } = self;
        format!("(D:{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z)")
    }

    /// The form of ISO 8601, for example `2024-01-31T23:59:00Z`.
    pub fn iso(&self) -> String {
        let Self { year, month, day, hour, minute, second } = self;
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub created: Option<DateTime>,
}

#[derive(Clone, Debug)]
pub struct PdfOptions {
    pub meta: Meta,
    pub compression: Compression,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    /// The color space of the vector shapes.
    pub space: Space,
    /// ICC profile of the printing condition.
    pub output_intent: Option<Vec<u8>>,
}

/// Writes the file. `Placed::image` is an index in `images`. The same image on many pages is
/// in the file one time, or one time for each visible part.
pub fn write(pages: &[Page], images: &[Raster], options: &PdfOptions) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("A PDF file needs one page or more".into());
    }
    // Collect the image parts that the pages use.
    let mut keys: Vec<Part> = Vec::new();
    let mut index: HashMap<Part, usize> = HashMap::new();
    let mut uses: Vec<Vec<(usize, Placed)>> = Vec::with_capacity(pages.len());
    for page in pages {
        let mut on_page = Vec::with_capacity(page.images.len());
        for placed in &page.images {
            let raster = images.get(placed.image).ok_or("A page uses an image that does not exist")?;
            let inside = placed.src.x.checked_add(placed.src.w).is_some_and(|r| r <= raster.w)
                && placed.src.y.checked_add(placed.src.h).is_some_and(|b| b <= raster.h);
            if !inside || placed.src.w == 0 || placed.src.h == 0 {
                return Err("A page uses pixels outside of an image".into());
            }
            let Some(src) = placed.visible_src() else { continue };
            let key = Part { image: placed.image, src, negative: page.negative };
            let n = *index.entry(key).or_insert_with(|| {
                keys.push(key);
                keys.len() - 1
            });
            on_page.push((n, placed.cropped(src)));
        }
        uses.push(on_page);
    }
    let encoded: Vec<Encoded> = keys.par_iter().map(|k| encode(&images[k.image], *k, options)).collect::<Result<_, _>>()?;

    let mut file = File::new();
    let (catalog, tree, info, metadata) = (file.reserve(), file.reserve(), file.reserve(), file.reserve());
    let mut spaces = Spaces::default();
    let vector_space = spaces.object(&mut file, &options.space);
    let all_inks = file.reserve();
    file.object(all_inks, &format!("[/Separation /All /DeviceCMYK {}]", tint_function([1.0; 4])));
    let mut numbers = Vec::with_capacity(encoded.len());
    for (key, e) in keys.iter().zip(encoded) {
        let raster = &images[key.image];
        let space = spaces.reference(&mut file, &raster.space);
        let size = format!("/Type /XObject /Subtype /Image /Width {} /Height {}", key.src.w, key.src.h);
        let mask = e.alpha.map(|(dict, data)| {
            let n = file.reserve();
            file.stream(n, &format!("{size} /ColorSpace /DeviceGray {dict}"), &data);
            n
        });
        let mask = mask.map_or(String::new(), |n| format!(" /SMask {n} 0 R"));
        let n = file.reserve();
        file.stream(n, &format!("{size} /ColorSpace {space} {}{mask}", e.dict), &e.data);
        numbers.push((n, !mask.is_empty()));
    }

    let page_numbers: Vec<usize> = pages.iter().map(|_| file.reserve()).collect();
    for ((page, uses), &number) in pages.iter().zip(&uses).zip(&page_numbers) {
        let frame = Frame::new(page)?;
        let content = page_content(page, &frame, uses, options);
        let body = file.reserve();
        file.stream(body, "/Filter /FlateDecode", &zlib(content.as_bytes()));
        let mut objects: Vec<usize> = uses.iter().map(|(n, _)| *n).collect();
        objects.sort_unstable();
        objects.dedup();
        let mut names = String::new();
        for n in &objects {
            let _ = write!(names, " /Im{n} {} 0 R", numbers[*n].0);
        }
        let mut dict = format!("<< /Type /Page /Parent {tree} 0 R /MediaBox {}", frame.rect(page.sheet()));
        let _ = write!(dict, " /BleedBox {} /TrimBox {}", frame.rect(page.bleed), frame.rect(page.trim));
        if frame.unit != 1.0 {
            let _ = write!(dict, " /UserUnit {}", num(frame.unit));
        }
        let _ = write!(dict, " /Resources << /ColorSpace << /CS0 {vector_space} /All {all_inks} 0 R >>");
        if !names.is_empty() {
            let _ = write!(dict, " /XObject <<{names} >>");
        }
        dict.push_str(" >>");
        if objects.iter().any(|n| numbers[*n].1) {
            // The color space for the calculation of transparent pixels.
            let _ = write!(dict, " /Group << /Type /Group /S /Transparency /CS {} >>", group_space(&options.space, &vector_space));
        }
        if let Some(ink) = &page.ink {
            let group: Vec<String> =
                pages.iter().zip(&page_numbers).filter(|(p, _)| p.ink.is_some()).map(|(_, n)| format!("{n} 0 R")).collect();
            let name = pdf_name(&ink.name);
            let _ = write!(
                dict,
                " /SeparationInfo << /Pages [{}] /DeviceColorant {name} /ColorSpace [/Separation {name} /DeviceCMYK {}] >>",
                group.join(" "),
                tint_function(ink.cmyk)
            );
        }
        let _ = write!(dict, " /Contents {body} 0 R >>");
        file.object(number, &dict);
    }

    let kids: Vec<String> = page_numbers.iter().map(|n| format!("{n} 0 R")).collect();
    file.object(tree, &format!("<< /Type /Pages /Count {} /Kids [{}] >>", kids.len(), kids.join(" ")));
    file.object(info, &info_dict(&options.meta));
    file.stream(metadata, "/Type /Metadata /Subtype /XML", xmp(&options.meta).as_bytes());
    let mut root = format!("<< /Type /Catalog /Pages {tree} 0 R /Metadata {metadata} 0 R");
    // A print dialog must not change the scale of a page that has a correct size.
    root.push_str(" /ViewerPreferences << /PrintScaling /None >>");
    if pages.iter().any(|p| !p.label.is_empty()) {
        root.push_str(" /PageLabels << /Nums [");
        for (i, p) in pages.iter().enumerate() {
            let label = if p.label.is_empty() { (i + 1).to_string() } else { p.label.clone() };
            let _ = write!(root, " {i} << /P {} >>", pdf_text(&label));
        }
        root.push_str(" ] >>");
    }
    if let Some(profile) = &options.output_intent {
        let found = icc::inspect(profile).ok_or("The press profile is damaged")?;
        let channels = found.channels().ok_or("The press profile has a color space that PDF cannot use")?;
        let n = file.reserve();
        file.stream(n, &format!("/N {channels} /Filter /FlateDecode"), &zlib(profile));
        let name = pdf_text(if found.description.is_empty() { "Custom" } else { &found.description });
        let _ = write!(
            root,
            " /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Custom) /Info {name} /DestOutputProfile {n} 0 R >>]"
        );
    }
    root.push_str(" >>");
    file.object(catalog, &root);
    file.finish(catalog, info)
}

/// A part of an image. The parts of a file are different from each other.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Part {
    image: usize,
    src: PxRect,
    negative: bool,
}

struct Encoded {
    /// The entries for the bits, the filter and the inversion.
    dict: String,
    data: Vec<u8>,
    alpha: Option<(String, Vec<u8>)>,
}

fn encode(raster: &Raster, part: Part, options: &PdfOptions) -> Result<Encoded, String> {
    let src = part.src;
    let channels = raster.space.channels();
    let rows = |r: std::ops::Range<u32>| PxRect::new(src.x, src.y + r.start, src.w, r.end - r.start);
    let mut dict = format!("/BitsPerComponent {}", raster.bits);
    if part.negative {
        let _ = write!(dict, " /Decode [{}]", vec!["1 0"; channels].join(" "));
    }
    let as_jpeg = options.compression == Compression::Jpeg && raster.bits == 8 && matches!(channels, 1 | 3 | 4);
    let data = if as_jpeg {
        dict.push_str(" /Filter /DCTDecode");
        jpeg::encode(src.w, src.h, channels, options.quality, &|r| (raster.read)(rows(r)))?
    } else {
        let (entries, data) = flate(src, channels, raster.bits, &|r| (raster.read)(rows(r)));
        dict.push_str(&entries);
        data
    };
    // Opacity is always lossless. JPEG would make a visible edge around objects.
    let alpha = raster.alpha.as_ref().map(|read| {
        let (entries, data) = flate(src, 1, raster.bits, &|r| read(rows(r)));
        (format!("/BitsPerComponent {}{entries}", raster.bits), data)
    });
    Ok(Encoded { dict, data, alpha })
}

fn flate(src: PxRect, channels: usize, bits: u8, read: &(dyn Fn(std::ops::Range<u32>) -> Vec<u8> + Sync)) -> (String, Vec<u8>) {
    let per_pixel = channels * bits as usize;
    let bytes = (src.w as usize * per_pixel).div_ceil(8);
    // The row filters do not help with 1-bit images.
    let filter = if bits < 8 { RowFilter::None } else { RowFilter::Best };
    let data = zlib_rows(Rows { count: src.h, bytes, step: (per_pixel / 8).max(1), filter }, read);
    let mut entries = " /Filter /FlateDecode".to_string();
    if filter == RowFilter::Best {
        let _ = write!(entries, " /DecodeParms << /Predictor 15 /Colors {channels} /BitsPerComponent {bits} /Columns {} >>", src.w);
    }
    (entries, data)
}

/// The numbered objects of a file.
struct File {
    out: Vec<u8>,
    /// Start of each object. Object 0 is not used.
    offsets: Vec<usize>,
}

impl File {
    fn new() -> Self {
        // The second line has bytes above 127, so transfer programs see a binary file.
        Self { out: b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(), offsets: vec![0] }
    }

    fn reserve(&mut self) -> usize {
        self.offsets.push(0);
        self.offsets.len() - 1
    }

    fn object(&mut self, number: usize, body: &str) {
        self.offsets[number] = self.out.len();
        self.out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }

    fn stream(&mut self, number: usize, entries: &str, data: &[u8]) {
        self.offsets[number] = self.out.len();
        self.out.reserve(data.len() + entries.len() + 100);
        self.out.extend_from_slice(format!("{number} 0 obj\n<< {entries} /Length {} >>\nstream\n", data.len()).as_bytes());
        self.out.extend_from_slice(data);
        self.out.extend_from_slice(b"\nendstream\nendobj\n");
    }

    fn finish(mut self, catalog: usize, info: usize) -> Result<Vec<u8>, String> {
        let start = self.out.len();
        // An offset in the table has 10 digits.
        if start as u64 >= 10_000_000_000 {
            return Err("The PDF file is larger than 10 GB".into());
        }
        let id = fingerprint(&self.out);
        let count = self.offsets.len();
        let mut table = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for o in &self.offsets[1..] {
            debug_assert!(*o > 0, "an object has a number and no content");
            let _ = write!(table, "{o:010} 00000 n \n");
        }
        let _ = write!(
            table,
            "trailer\n<< /Size {count} /Root {catalog} 0 R /Info {info} 0 R /ID [<{id:032x}> <{id:032x}>] >>\nstartxref\n{start}\n%%EOF\n"
        );
        self.out.extend_from_slice(table.as_bytes());
        Ok(self.out)
    }
}

/// An identifier from the content of the file (FNV-1a on words of 8 bytes). The same content
/// gives the same identifier.
fn fingerprint(data: &[u8]) -> u128 {
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013B;
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for c in data.chunks(8) {
        let mut word = [0u8; 8];
        word[..c.len()].copy_from_slice(c);
        h = (h ^ u64::from_le_bytes(word) as u128).wrapping_mul(PRIME);
        // The product moves bits only up. This brings them back to the low half.
        h ^= h >> 64;
    }
    h
}

/// The color space objects of a file. Each profile is in the file one time.
#[derive(Default)]
struct Spaces(Vec<(Space, String)>);

impl Spaces {
    /// The name of a device color space, or a reference to an object.
    fn reference(&mut self, file: &mut File, space: &Space) -> String {
        match space {
            Space::Gray => return "/DeviceGray".into(),
            Space::Rgb => return "/DeviceRGB".into(),
            Space::Cmyk => return "/DeviceCMYK".into(),
            Space::Icc(_) | Space::Inks(_) => {}
        }
        if let Some((_, text)) = self.0.iter().find(|(s, _)| s == space) {
            return text.clone();
        }
        let n = file.reserve();
        match space {
            Space::Icc(profile) => {
                let p = file.reserve();
                file.stream(p, "/N 3 /Alternate /DeviceRGB /Filter /FlateDecode", &zlib(profile));
                file.object(n, &format!("[/ICCBased {p} 0 R]"));
            }
            Space::Inks(spots) => {
                let f = file.reserve();
                let range = vec!["0 1"; 4 + spots.len()].join(" ");
                let entries = format!("/FunctionType 4 /Domain [{range}] /Range [0 1 0 1 0 1 0 1]");
                file.stream(f, &entries, mix_program(spots).as_bytes());
                let names: Vec<String> = Ink::process().iter().chain(spots).map(|i| pdf_name(&i.name)).collect();
                file.object(n, &format!("[/DeviceN [{}] /DeviceCMYK {f} 0 R]", names.join(" ")));
            }
            _ => {}
        }
        let text = format!("{n} 0 R");
        self.0.push((space.clone(), text.clone()));
        text
    }

    /// The color space of the vector shapes as an array or a reference. `cs` with the name of
    /// a resource cannot use the short names.
    fn object(&mut self, file: &mut File, space: &Space) -> String {
        match space {
            Space::Icc(_) => self.reference(file, space),
            Space::Gray => "/DeviceGray".into(),
            Space::Rgb => "/DeviceRGB".into(),
            Space::Cmyk | Space::Inks(_) => "/DeviceCMYK".into(),
        }
    }
}

fn group_space(space: &Space, vector_space: &str) -> String {
    match space {
        Space::Icc(_) => vector_space.to_string(),
        Space::Gray => "/DeviceGray".into(),
        Space::Rgb => "/DeviceRGB".into(),
        Space::Cmyk | Space::Inks(_) => "/DeviceCMYK".into(),
    }
}

/// A function from the amount of one ink to its color.
fn tint_function(cmyk: [f64; 4]) -> String {
    let full = cmyk.map(num).join(" ");
    format!("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{full}] /N 1 >>")
}

/// A calculator function for viewers without spot inks: it adds the color of each spot ink
/// to the process inks. The viewer limits the result to the range of the function.
fn mix_program(spots: &[Ink]) -> String {
    let inputs = 4 + spots.len();
    let mut p = String::from("{");
    for channel in 0..4 {
        // The stack has all inputs and the results of the channels before this one.
        let _ = write!(p, " {} index", inputs - 1);
        for (i, spot) in spots.iter().enumerate() {
            let depth = inputs + channel + 1 - (4 + i) - 1;
            let _ = write!(p, " {depth} index {} mul add", num(spot.cmyk[channel]));
        }
    }
    let _ = write!(p, " {} 4 roll", inputs + 4);
    for _ in 0..inputs {
        p.push_str(" pop");
    }
    p.push_str(" }");
    p
}

/// The change from page coordinates to PDF coordinates.
struct Frame {
    w: f64,
    h: f64,
    /// Points in one user unit.
    unit: f64,
    mirrored: bool,
}

impl Frame {
    fn new(page: &Page) -> Result<Self, String> {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        if !ok(page.w) || !ok(page.h) {
            return Err("The page size is not possible".into());
        }
        let unit = (page.w.max(page.h) / MAX_UNITS).ceil().max(1.0);
        Ok(Self { w: page.w, h: page.h, unit, mirrored: page.emulsion_down })
    }

    fn at(&self, x: f64, y: f64) -> (f64, f64) {
        let x = if self.mirrored { self.w - x } else { x };
        (x / self.unit, (self.h - y) / self.unit)
    }

    /// The rectangle as an array of its lower left and upper right corner.
    fn rect(&self, r: Rect) -> String {
        let (a, b) = (self.at(r.x, r.y), self.at(r.right(), r.bottom()));
        format!("[{} {} {} {}]", num(a.0.min(b.0)), num(a.1.min(b.1)), num(a.0.max(b.0)), num(a.1.max(b.1)))
    }
}

fn page_content(page: &Page, frame: &Frame, uses: &[(usize, Placed)], options: &PdfOptions) -> String {
    let mut c = String::new();
    let space = &options.space;
    if page.negative {
        // The paper of a negative has full ink.
        shape_content(&mut c, &Shape::fill(rect_outline(page.sheet()), Paint::Registration(0.0)), frame, space, true);
    }
    if let Some((area, paint)) = page.background {
        shape_content(&mut c, &Shape::fill(rect_outline(area), paint), frame, space, page.negative);
    }
    for (n, placed) in uses {
        c.push_str("q\n");
        if !placed.clip.contains(placed.dst) {
            let v = placed.clip;
            let (a, b) = (frame.at(v.x, v.y), frame.at(v.right(), v.bottom()));
            let (x, y) = (a.0.min(b.0), a.1.min(b.1));
            let _ = writeln!(c, "{} {} {} {} re W n", num(x), num(y), num((a.0 - b.0).abs()), num((a.1 - b.1).abs()));
        }
        // The unit square of the image has its origin in the lower left corner.
        let s = placed.src;
        let corner = |x: u32, y: u32| {
            let p = placed.map(x as f64, y as f64);
            frame.at(p.0, p.1)
        };
        let origin = corner(s.x, s.y + s.h);
        let (right, top) = (corner(s.x + s.w, s.y + s.h), corner(s.x, s.y));
        let m = [right.0 - origin.0, right.1 - origin.1, top.0 - origin.0, top.1 - origin.1, origin.0, origin.1];
        let _ = writeln!(c, "{} cm\n/Im{n} Do\nQ", m.map(fine).join(" "));
    }
    for shape in &page.shapes {
        shape_content(&mut c, shape, frame, space, page.negative);
    }
    c
}

fn shape_content(c: &mut String, shape: &Shape, frame: &Frame, space: &Space, negative: bool) {
    if shape.outline.is_empty() {
        return;
    }
    let stroke = match shape.style {
        Style::Fill => None,
        Style::Stroke(w) => Some(w / frame.unit),
    };
    c.push_str(&color_operators(space, shape.paint, negative, stroke.is_some()));
    if let Some(w) = stroke {
        let _ = writeln!(c, "{} w 0 J 0 j 10 M", num(w));
    }
    let at = |x: f32, y: f32| {
        let p = frame.at(x as f64, y as f64);
        format!("{} {}", num(p.0), num(p.1))
    };
    let mut pen = (0.0f32, 0.0f32);
    let mut start = pen;
    let mut open = false;
    for seg in &shape.outline.segs {
        // A contour that starts without a move starts at the current point.
        if !open && !matches!(seg, Seg::Move(..) | Seg::Close) {
            let _ = writeln!(c, "{} m", at(pen.0, pen.1));
            open = true;
        }
        match *seg {
            Seg::Move(x, y) => {
                let _ = writeln!(c, "{} m", at(x, y));
                pen = (x, y);
                start = pen;
                open = true;
            }
            Seg::Line(x, y) => {
                let _ = writeln!(c, "{} l", at(x, y));
                pen = (x, y);
            }
            Seg::Quad(qx, qy, x, y) => {
                // PDF has only cubic curves. This one has the same shape.
                let third = |a: f32, q: f32| a + (q - a) * 2.0 / 3.0;
                let (a, b) = ((third(pen.0, qx), third(pen.1, qy)), (third(x, qx), third(y, qy)));
                let _ = writeln!(c, "{} {} {} c", at(a.0, a.1), at(b.0, b.1), at(x, y));
                pen = (x, y);
            }
            Seg::Cubic(ax, ay, bx, by, x, y) => {
                let _ = writeln!(c, "{} {} {} c", at(ax, ay), at(bx, by), at(x, y));
                pen = (x, y);
            }
            Seg::Close => {
                if open {
                    c.push_str("h\n");
                }
                pen = start;
                open = false;
            }
        }
    }
    c.push_str(if stroke.is_some() { "S\n" } else { "f\n" });
}

/// The operators that select a color for the next shape.
fn color_operators(space: &Space, paint: Paint, negative: bool, stroke: bool) -> String {
    let list = |v: &[f64]| v.iter().map(|x| num(if negative { 1.0 - x } else { *x })).collect::<Vec<_>>().join(" ");
    let pick = |fill: &'static str, line: &'static str| if stroke { line } else { fill };
    match (space, paint) {
        (Space::Cmyk | Space::Inks(_), Paint::Registration(t)) => {
            format!("/All {} {} {}\n", pick("cs", "CS"), list(&[t]), pick("scn", "SCN"))
        }
        (Space::Cmyk | Space::Inks(_), _) => format!("{} {}\n", list(&paint_cmyk(paint)), pick("k", "K")),
        (Space::Gray, _) => format!("{} {}\n", list(&[paint_gray(paint)]), pick("g", "G")),
        (Space::Rgb, _) => format!("{} {}\n", list(&paint_rgb(paint)), pick("rg", "RG")),
        (Space::Icc(_), _) => {
            format!("/CS0 {} {} {}\n", pick("cs", "CS"), list(&paint_rgb(paint)), pick("sc", "SC"))
        }
    }
}

/// The color of a shape as red, green and blue from 0 to 1.
pub fn paint_rgb(paint: Paint) -> [f64; 3] {
    match paint {
        Paint::Registration(t) => [1.0 - t.clamp(0.0, 1.0); 3],
        Paint::Process([c, m, y, k]) => [c, m, y].map(|v| (1.0 - v.clamp(0.0, 1.0)) * (1.0 - k.clamp(0.0, 1.0))),
        Paint::Color(c) => c.map(|v| v as f64 / 255.0),
    }
}

fn paint_gray(paint: Paint) -> f64 {
    match paint {
        Paint::Registration(t) => 1.0 - t.clamp(0.0, 1.0),
        _ => super::raster::luminance8(paint_rgb(paint).map(|v| (v * 255.0).round() as u8)) as f64 / 255.0,
    }
}

fn paint_cmyk(paint: Paint) -> [f64; 4] {
    match paint {
        Paint::Registration(t) => [t.clamp(0.0, 1.0); 4],
        Paint::Process(v) => v.map(|x| x.clamp(0.0, 1.0)),
        Paint::Color([r, g, b]) => {
            let ink = rgb_to_cmyk(r, g, b);
            [ink.c, ink.m, ink.y, ink.k].map(|v| v as f64 / 255.0)
        }
    }
}

/// A number with at most 4 decimals. PDF has no exponents.
fn num(v: f64) -> String {
    decimals(v, 4)
}

/// More decimals for the scale of an image.
fn fine(v: f64) -> String {
    decimals(v, 6)
}

fn decimals(v: f64, n: usize) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let mut s = format!("{v:.n$}");
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if s == "-0" { "0".into() } else { s }
}

/// A name object. Bytes that are not regular characters become `#` and two digits.
fn pdf_name(name: &str) -> String {
    let mut out = String::from("/");
    for b in name.bytes() {
        if b.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&b) {
            out.push(b as char);
        } else if b != 0 {
            let _ = write!(out, "#{b:02X}");
        }
    }
    out
}

/// A text string: ASCII, or UTF-16 with a byte order mark.
fn pdf_text(text: &str) -> String {
    if text.bytes().all(|b| (32..127).contains(&b)) {
        let mut out = String::from("(");
        for c in text.chars() {
            if matches!(c, '(' | ')' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push(')');
        return out;
    }
    let mut out = String::from("<FEFF");
    for u in text.encode_utf16() {
        let _ = write!(out, "{u:04X}");
    }
    out.push('>');
    out
}

fn info_dict(m: &Meta) -> String {
    let mut d = String::from("<<");
    for (key, text) in [("Title", &m.title), ("Author", &m.author), ("Subject", &m.subject), ("Keywords", &m.keywords)] {
        if !text.is_empty() {
            let _ = write!(d, " /{key} {}", pdf_text(text));
        }
    }
    let _ = write!(d, " /Creator ({PRODUCER}) /Producer ({PRODUCER})");
    if let Some(t) = m.created {
        let _ = write!(d, " /CreationDate {0} /ModDate {0}", t.pdf());
    }
    d.push_str(" /Trapped /False >>");
    d
}

/// Text for XML. XML has no form for most control characters, so they are removed.
fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\u{FFFE}' | '\u{FFFF}' => {}
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

/// The metadata as XMP. The values are the same as in the information dictionary.
fn xmp(m: &Meta) -> String {
    let mut d = String::from(concat!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
        "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"",
        " xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\n",
        "<dc:format>application/pdf</dc:format>\n",
    ));
    let languages = |tag: &str, text: &str| {
        format!("<dc:{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:{tag}>\n", xml(text))
    };
    if !m.title.is_empty() {
        d.push_str(&languages("title", &m.title));
    }
    if !m.subject.is_empty() {
        d.push_str(&languages("description", &m.subject));
    }
    if !m.author.is_empty() {
        let _ = writeln!(d, "<dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>", xml(&m.author));
    }
    if !m.keywords.is_empty() {
        let _ = writeln!(d, "<pdf:Keywords>{}</pdf:Keywords>", xml(&m.keywords));
    }
    let _ = writeln!(d, "<pdf:Producer>{PRODUCER}</pdf:Producer>\n<xmp:CreatorTool>{PRODUCER}</xmp:CreatorTool>");
    if let Some(t) = m.created {
        let t = t.iso();
        let _ = writeln!(d, "<xmp:CreateDate>{t}</xmp:CreateDate>\n<xmp:ModifyDate>{t}</xmp:ModifyDate>");
    }
    d.push_str("</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>");
    d
}

#[cfg(test)]
pub mod tests {
    use super::super::layout::{Art, Info, single, tiles};
    use super::super::marks::{Bars, PageText};
    use super::super::paper::find;
    use super::super::setup::{PageSetup, PaperSize, ScaleMode};
    use super::super::shape::{Edges, circle, line, text_outline};
    use super::super::stream::tests::{inflate, unfilter};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;
    use crate::studio5::outline::Outline;

    /// A small PDF reader for the tests. It reads objects only through the cross-reference
    /// table, so a wrong offset makes a test fail.
    pub struct Reader<'a> {
        pub data: &'a [u8],
        offsets: Vec<usize>,
        pub trailer: String,
    }

    fn find_bytes(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
        data[from..].windows(what.len()).position(|w| w == what).map(|p| p + from)
    }

    impl<'a> Reader<'a> {
        pub fn new(data: &'a [u8]) -> Self {
            assert!(data.starts_with(b"%PDF-1.7\n%") && data.ends_with(b"%%EOF\n"));
            let tail = String::from_utf8_lossy(&data[data.len() - 40..]).into_owned();
            let start: usize = tail.split("startxref\n").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
            let table = std::str::from_utf8(&data[start..]).unwrap();
            let mut lines = table.split_inclusive('\n');
            assert_eq!(lines.next(), Some("xref\n"));
            let count: usize = lines.next().unwrap().trim().strip_prefix("0 ").unwrap().parse().unwrap();
            let offsets: Vec<usize> = (0..count)
                .map(|i| {
                    let l = lines.next().unwrap();
                    assert_eq!(l.len(), 20, "each entry has 20 bytes");
                    assert!(l.ends_with(if i == 0 { " 65535 f \n" } else { " 00000 n \n" }));
                    l[..10].parse().unwrap()
                })
                .collect();
            for (i, o) in offsets.iter().enumerate().skip(1) {
                assert!(data[*o..].starts_with(format!("{i} 0 obj\n").as_bytes()), "object {i}");
            }
            let trailer = table.split("trailer\n").nth(1).unwrap().split("startxref").next().unwrap().to_string();
            assert!(trailer.contains(&format!("/Size {count} ")));
            let r = Self { data, offsets, trailer };
            // All references lead to an object.
            for i in 1..count {
                let d = r.dict(i);
                let words: Vec<&str> = d.split(|c: char| c.is_whitespace() || "[]<>".contains(c)).collect();
                for w in words.windows(3) {
                    if w[2] == "R" && w[1] == "0" {
                        assert!((1..count).contains(&w[0].parse().unwrap()), "{d}");
                    }
                }
            }
            r
        }

        pub fn count(&self) -> usize {
            self.offsets.len()
        }

        /// The text of an object without its stream data.
        pub fn dict(&self, n: usize) -> String {
            let start = self.offsets[n];
            let head = find_bytes(self.data, b"\n", start).unwrap() + 1;
            let end = find_bytes(self.data, b"\nendobj", head).unwrap();
            let end = find_bytes(&self.data[..end], b"\nstream\n", head).unwrap_or(end);
            String::from_utf8_lossy(&self.data[head..end]).into_owned()
        }

        /// The bytes of a stream after the filters.
        pub fn stream(&self, n: usize) -> Vec<u8> {
            let d = self.dict(n);
            let start = find_bytes(self.data, b"\nstream\n", self.offsets[n]).unwrap() + 8;
            let len: usize = value(&d, "Length").parse().unwrap();
            let raw = &self.data[start..start + len];
            assert!(self.data[start + len..].starts_with(b"\nendstream\nendobj\n"));
            if !d.contains("/FlateDecode") {
                return raw.to_vec();
            }
            let raw = inflate(raw);
            if !d.contains("/Predictor 15") {
                return raw;
            }
            let part = d.split("/Predictor 15").nth(1).unwrap();
            let n = |k: &str| value(part, k).parse::<usize>().unwrap();
            let step = n("Colors") * n("BitsPerComponent") / 8;
            unfilter(&raw, step * n("Columns"), step)
        }

        pub fn root(&self) -> String {
            self.dict(reference(&self.trailer, "Root"))
        }

        pub fn pages(&self) -> Vec<String> {
            let tree = self.dict(reference(&self.root(), "Pages"));
            let kids = tree.split("/Kids [").nth(1).unwrap().split(']').next().unwrap();
            kids.split(" 0 R").filter(|k| !k.is_empty()).map(|k| self.dict(k.trim().parse().unwrap())).collect()
        }

        pub fn content(&self, page: &str) -> String {
            String::from_utf8(self.stream(reference(page, "Contents"))).unwrap()
        }

        /// The objects of the images on a page.
        pub fn images(&self, page: &str) -> Vec<usize> {
            let Some(part) = page.split("/XObject <<").nth(1) else { return Vec::new() };
            let list = part.split(">>").next().unwrap();
            list.split(" 0 R").filter_map(|k| k.split_whitespace().last()).map(|n| n.parse().unwrap()).collect()
        }
    }

    /// The value after a key: one number, one name or one array.
    pub fn value(dict: &str, key: &str) -> String {
        let after = dict.split(&format!("/{key} ")).nth(1).unwrap_or_else(|| panic!("no {key} in {dict}"));
        if let Some(a) = after.strip_prefix('[') {
            return a.split(']').next().unwrap().to_string();
        }
        after.split_whitespace().next().unwrap().to_string()
    }

    pub fn reference(dict: &str, key: &str) -> usize {
        value(dict, key).parse().unwrap()
    }

    pub fn numbers(text: &str) -> Vec<f64> {
        text.split_whitespace().map(|n| n.parse().unwrap()).collect()
    }

    pub fn gradient(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 7) as u8, (y * 5) as u8, (x + y) as u8, 255));
            }
        }
        s
    }

    pub fn options(space: Space) -> PdfOptions {
        PdfOptions { meta: Meta::default(), compression: Compression::Flate, quality: 90, space, output_intent: None }
    }

    fn page_with(w: f64, h: f64, images: Vec<Placed>, shapes: Vec<Shape>) -> Page {
        let sheet = Rect::new(0.0, 0.0, w, h);
        Page {
            label: String::new(),
            w,
            h,
            trim: sheet,
            bleed: sheet,
            live: sheet,
            background: None,
            images,
            shapes,
            emulsion_down: false,
            negative: false,
            ink: None,
        }
    }

    fn placed(art: (u32, u32), dst: Rect) -> Placed {
        Placed { image: 0, full: art, src: PxRect::new(0, 0, art.0, art.1), dst, clip: dst, turns: 0 }
    }

    #[test]
    fn dates_are_correct() {
        for (seconds, want) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_709_251_199, "2024-02-29T23:59:59Z"),
            (4_102_444_800, "2100-01-01T00:00:00Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(DateTime::from_unix(seconds).iso(), want);
        }
        assert_eq!(DateTime::from_unix(951_782_400).pdf(), "(D:20000229000000Z)");
    }

    #[test]
    fn an_rgb_page_has_the_pixels_the_boxes_and_a_valid_table() {
        let s = gradient(30, 20);
        let mut page = page_with(200.0, 100.0, vec![placed((30, 20), Rect::new(10.0, 20.0, 60.0, 40.0))], Vec::new());
        page.trim = Rect::new(10.0, 20.0, 60.0, 40.0);
        page.bleed = page.trim.grow(3.5);
        let data = write(&[page], &[Raster::from_surface(&s, Space::Rgb, None)], &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        let p = &r.pages()[0];
        assert_eq!(value(p, "MediaBox"), "0 0 200 100");
        assert_eq!(value(p, "TrimBox"), "10 40 70 80");
        assert_eq!(value(p, "BleedBox"), "6.5 36.5 73.5 83.5");
        assert!(!p.contains("UserUnit") && !p.contains("Group"));
        assert_eq!(r.content(p), "q\n60 0 0 40 10 40 cm\n/Im0 Do\nQ\n");
        let image = r.images(p)[0];
        let d = r.dict(image);
        assert_eq!((value(&d, "Width"), value(&d, "Height"), value(&d, "ColorSpace")), ("30".into(), "20".into(), "/DeviceRGB".into()));
        let rgb: Vec<u8> = s.data.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        assert!(r.stream(image) == rgb);
        assert!(r.root().contains("/PrintScaling /None"));
        // The same input gives the same bytes.
        let empty = || write(&[page_with(1.0, 1.0, Vec::new(), Vec::new())], &[], &options(Space::Rgb));
        assert_eq!(empty(), empty());
    }

    #[test]
    fn a_turned_image_keeps_its_corners() {
        let s = gradient(4, 2);
        for turns in 0..4u8 {
            let dst = if turns % 2 == 0 { Rect::new(10.0, 10.0, 40.0, 20.0) } else { Rect::new(10.0, 10.0, 20.0, 40.0) };
            let p = Placed { turns, ..placed((4, 2), dst) };
            let page = page_with(100.0, 100.0, vec![p], Vec::new());
            let data = write(&[page], &[Raster::from_surface(&s, Space::Rgb, None)], &options(Space::Rgb)).unwrap();
            let r = Reader::new(&data);
            let c = r.content(&r.pages()[0]);
            let m = numbers(c.lines().nth(1).unwrap().strip_suffix(" cm").unwrap());
            // The top left pixel corner is (0, 1) in the unit square of the image.
            let top_left = (m[2] + m[4], m[3] + m[5]);
            let want = p.map(0.0, 0.0);
            assert!((top_left.0 - want.0).abs() < 1e-3 && (top_left.1 - (100.0 - want.1)).abs() < 1e-3, "{turns}: {m:?}");
            assert!((m[0] * m[3] - m[1] * m[2] - 800.0).abs() < 1e-6, "not mirrored");
        }
    }

    #[test]
    fn each_color_space_writes_its_samples() {
        let icc = std::sync::Arc::new(icc::srgb().to_vec());
        let s = gradient(9, 3);
        let all = PxRect::new(0, 0, 9, 3);
        let inks: Vec<u8> = (0..9 * 3 * 6).map(|v| (v * 11) as u8).collect();
        let spots = Space::Inks(vec![Ink::new("PANTONE 185 C", [0.0, 0.9, 0.8, 0.0]), Ink::new("Größe/1", [0.1, 0.0, 0.0, 0.2])]);
        let deep = crate::studio5::deep::DeepBuffer::from_surface(&s);
        let rasters = [
            Raster::from_surface(&s, Space::Gray, None),
            Raster::from_surface(&s, Space::Icc(icc.clone()), None),
            Raster::from_inks(9, 3, Space::Cmyk, &inks[..108]),
            Raster::from_inks(9, 3, spots, &inks),
            Raster::from_deep(&deep, false, Space::Rgb, None),
            Raster {
                w: 9,
                h: 3,
                bits: 1,
                space: Space::Gray,
                read: Box::new(|r| vec![0b1010_1010, 0x80].repeat(r.h as usize)),
                alpha: None,
            },
        ];
        let pages: Vec<Page> = (0..rasters.len())
            .map(|image| page_with(90.0, 30.0, vec![Placed { image, ..placed((9, 3), Rect::new(0.0, 0.0, 90.0, 30.0)) }], Vec::new()))
            .collect();
        let data = write(&pages, &rasters, &options(Space::Icc(icc))).unwrap();
        let r = Reader::new(&data);
        let expected = [("/DeviceGray", 8), ("", 8), ("/DeviceCMYK", 8), ("", 8), ("/DeviceRGB", 16), ("/DeviceGray", 1)];
        for (i, page) in r.pages().iter().enumerate() {
            let n = r.images(page)[0];
            let d = r.dict(n);
            assert!(r.stream(n) == (rasters[i].read)(all), "{i}");
            assert_eq!(value(&d, "BitsPerComponent"), expected[i].1.to_string());
            if !expected[i].0.is_empty() {
                assert_eq!(value(&d, "ColorSpace"), expected[i].0);
            }
        }
        // The image and the shapes share one profile object.
        let profiles = (1..r.count()).filter(|n| r.dict(*n).contains("/N 3 /Alternate")).count();
        assert_eq!(profiles, 1);
        let device_n = (1..r.count()).map(|n| r.dict(n)).find(|d| d.starts_with("[/DeviceN")).unwrap();
        assert!(device_n.contains("[/Cyan /Magenta /Yellow /Black /PANTONE#20185#20C /Gr#C3#B6#C3#9Fe#2F1] /DeviceCMYK"));
    }

    #[test]
    fn transparent_images_have_a_soft_mask_and_a_group() {
        let mut s = gradient(6, 5);
        s.data[3] = 0;
        s.data[7] = 99;
        for (compression, filter) in [(Compression::Flate, "/FlateDecode"), (Compression::Jpeg, "/DCTDecode")] {
            let page = page_with(60.0, 50.0, vec![placed((6, 5), Rect::new(0.0, 0.0, 60.0, 50.0))], Vec::new());
            let o = PdfOptions { compression, ..options(Space::Rgb) };
            let data = write(&[page], &[Raster::from_surface(&s, Space::Rgb, None)], &o).unwrap();
            let r = Reader::new(&data);
            let p = &r.pages()[0];
            assert!(p.contains("/Group << /Type /Group /S /Transparency /CS /DeviceRGB >>"));
            let d = r.dict(r.images(p)[0]);
            assert_eq!(value(&d, "Filter"), filter);
            let mask = r.stream(reference(&d, "SMask"));
            assert_eq!((mask.len(), &mask[..3]), (30, &[0, 99, 255][..]));
        }
    }

    #[test]
    fn neighbor_tiles_store_only_the_pixels_that_they_show() {
        let s = gradient(200, 100);
        let setup = PageSetup {
            paper: PaperSize::Named(find("A6").unwrap()),
            margins: Edges::all(20.0),
            overlap: 10.0,
            scale_mode: ScaleMode::PrintSize,
            ..PageSetup::for_tiles()
        };
        let text = PageText::default();
        let l = tiles(&setup, &Art::new(200, 100, 20.0), Info { text: &text, bars: Bars::Rgb }).unwrap();
        assert_eq!(l.pages.len(), 3);
        let data = write(&l.pages, &[Raster::from_surface(&s, Space::Rgb, None)], &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        let mut rows = 0;
        for (page, p) in l.pages.iter().zip(r.pages()) {
            let d = r.dict(r.images(&p)[0]);
            let src = page.images[0].visible_src().unwrap();
            assert_eq!((value(&d, "Width"), value(&d, "Height")), (src.w.to_string(), src.h.to_string()));
            assert!(src.w < 200, "a part of the image");
            rows += src.h;
            assert!(r.content(&p).contains(" re W n\n"));
        }
        assert!(rows > 100);
        assert!(r.root().contains("/PageLabels << /Nums [ 0 << /P (A1) >> 1 << /P (A2) >>"));
        // The same part on two pages is in the file one time.
        let twice = [l.pages[0].clone(), l.pages[0].clone()];
        let data = write(&twice, &[Raster::from_surface(&s, Space::Rgb, None)], &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        assert_eq!(r.images(&r.pages()[0]), r.images(&r.pages()[1]));
    }

    #[test]
    fn a_mirrored_negative_page_changes_all_parts() {
        let s = gradient(10, 10);
        let mut o = Outline::new();
        line(&mut o, 5.0, 10.0, 25.0, 10.0);
        let shapes = vec![
            Shape::stroke(o, Paint::Registration(1.0), 0.5),
            Shape::fill(rect_outline(Rect::new(0.0, 0.0, 1.0, 1.0)), Paint::Color([255, 0, 51])),
        ];
        let mut page = page_with(100.0, 50.0, vec![placed((10, 10), Rect::new(10.0, 10.0, 30.0, 30.0))], shapes);
        page.trim = Rect::new(10.0, 10.0, 30.0, 30.0);
        page.emulsion_down = true;
        page.negative = true;
        let data = write(&[page], &[Raster::from_surface(&s, Space::Rgb, None)], &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        let p = &r.pages()[0];
        assert_eq!(value(p, "TrimBox"), "60 10 90 40");
        assert_eq!(value(&r.dict(r.images(p)[0]), "Decode"), "1 0 1 0 1 0");
        let c = r.content(p);
        let lines: Vec<&str> = c.lines().collect();
        assert_eq!(lines[0], "0 0 0 rg", "white paper becomes black");
        assert!(lines.contains(&"-30 0 0 30 90 10 cm"));
        assert!(lines.contains(&"1 1 1 RG") && lines.contains(&"95 40 m") && lines.contains(&"75 40 l"));
        assert!(lines.contains(&"0 1 0.8 rg"));
    }

    #[test]
    fn shapes_use_the_color_space_of_the_file() {
        let square = |p| Shape::fill(rect_outline(Rect::new(0.0, 0.0, 9.0, 9.0)), p);
        let shapes = vec![square(Paint::Registration(0.25)), square(Paint::Process([0.1, 0.2, 0.3, 0.5])), square(Paint::Color([0, 0, 0]))];
        let color = |space: Space| {
            let page = page_with(9.0, 9.0, Vec::new(), shapes.clone());
            let data = write(&[page], &[], &options(space)).unwrap();
            let r = Reader::new(&data);
            let c = r.content(&r.pages()[0]);
            let is_color = |l: &&str| ["rg", "g", "k", "scn", "sc"].contains(&l.split(' ').next_back().unwrap());
            c.lines().filter(is_color).map(str::to_string).collect::<Vec<_>>()
        };
        assert_eq!(color(Space::Rgb), ["0.75 0.75 0.75 rg", "0.45 0.4 0.35 rg", "0 0 0 rg"]);
        assert_eq!(color(Space::Cmyk), ["/All cs 0.25 scn", "0.1 0.2 0.3 0.5 k", "0 0 0 1 k"]);
        assert_eq!(color(Space::Gray)[0], "0.75 g");
        let icc = std::sync::Arc::new(icc::srgb().to_vec());
        assert_eq!(color(Space::Icc(icc))[2], "/CS0 cs 0 0 0 sc");
    }

    #[test]
    fn curves_and_text_become_paths() {
        let mut o = Outline::new();
        circle(&mut o, 50.0, 50.0, 10.0);
        o.move_to(0.0, 0.0);
        o.quad_to(3.0, 6.0, 6.0, 0.0);
        let shapes =
            vec![Shape::fill(o, Paint::Registration(1.0)), Shape::fill(text_outline("Ä", 10.0, 5.0, 20.0), Paint::Registration(1.0))];
        let data = write(&[page_with(100.0, 100.0, Vec::new(), shapes)], &[], &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        let c = r.content(&r.pages()[0]);
        assert_eq!(c.lines().next(), Some("0 0 0 rg"));
        assert!(c.contains("60 50 m\n60 44.4772 55.5228 40 50 40 c\n"));
        // The quadratic curve as a cubic curve.
        assert!(c.contains("0 100 m\n2 96 4 96 6 100 c\n"));
        assert!(!r.pages()[0].contains("/Font"));
        assert_eq!(c.matches("\nf\n").count(), 2);
    }

    #[test]
    fn a_very_large_page_uses_a_user_unit() {
        let s = gradient(10, 10);
        let page = page_with(30_000.0, 14_401.0, vec![placed((10, 10), Rect::new(0.0, 0.0, 30_000.0, 14_401.0))], Vec::new());
        let data = write(&[page], &[Raster::from_surface(&s, Space::Rgb, None)], &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        let p = &r.pages()[0];
        let unit: f64 = value(p, "UserUnit").parse().unwrap();
        let b = numbers(&value(p, "MediaBox"));
        assert_eq!(unit, 3.0);
        assert!((b[2] * unit - 30_000.0).abs() < 1e-3 && (b[3] * unit - 14_401.0).abs() < 1e-3);
        assert!(r.content(p).contains("10000 0 0 4800.333333 0 0 cm"));
    }

    #[test]
    fn metadata_accepts_all_characters() {
        let meta = Meta {
            title: "Plakat (A&B) \\ <1>".into(),
            author: "Zoë 東京 😀".into(),
            subject: "a\u{0}b\"c".into(),
            keywords: "one, two".into(),
            created: Some(DateTime::from_unix(951_782_400)),
        };
        let page = Page { label: "Seite Ä".into(), ..page_with(10.0, 10.0, Vec::new(), Vec::new()) };
        let data = write(&[page], &[], &PdfOptions { meta, ..options(Space::Rgb) }).unwrap();
        let r = Reader::new(&data);
        let info = r.dict(reference(&r.trailer, "Info"));
        assert!(info.contains("/Title (Plakat \\(A&B\\) \\\\ <1>)"), "{info}");
        assert!(info.contains("/Author <FEFF005A006F00EB00206771"), "{info}");
        assert!(info.contains("/CreationDate (D:20000229000000Z)"));
        let xmp = String::from_utf8(r.stream(reference(&r.root(), "Metadata"))).unwrap();
        assert!(xmp.contains("Plakat (A&amp;B) \\ &lt;1&gt;") && xmp.contains("Zoë 東京 😀") && xmp.contains("ab&quot;c"));
        assert!(r.root().contains("<FEFF005300650069007400650020"));
    }

    #[test]
    fn an_output_intent_needs_a_valid_profile() {
        let page = [page_with(10.0, 10.0, Vec::new(), Vec::new())];
        let profile = icc::tests::stub(b"prtr", b"CMYK", "Coated Test");
        let o = PdfOptions { output_intent: Some(profile.clone()), ..options(Space::Cmyk) };
        let data = write(&page, &[], &o).unwrap();
        let r = Reader::new(&data);
        let root = r.root();
        assert!(root.contains("/S /GTS_PDFX") && root.contains("/Info (Coated Test)"));
        let n = reference(&root, "DestOutputProfile");
        assert!(r.dict(n).starts_with("<< /N 4 ") && r.stream(n) == profile);
        // The file does not claim a PDF/X version.
        assert!(!String::from_utf8_lossy(&data).contains("GTS_PDFXVersion"));
        let o = PdfOptions { output_intent: Some(vec![1, 2, 3]), ..options(Space::Cmyk) };
        assert!(write(&page, &[], &o).is_err());
    }

    #[test]
    fn the_mix_function_adds_the_spot_inks() {
        let spots = [Ink::new("A", [0.1, 0.9, 0.0, 0.0]), Ink::new("B", [0.0, 0.5, 0.25, 0.75])];
        let run = |inputs: &[f64]| {
            let mut stack = inputs.to_vec();
            for word in mix_program(&spots).trim_matches(['{', '}']).split_whitespace() {
                match word {
                    "index" => {
                        let n = stack.pop().unwrap() as usize;
                        stack.push(stack[stack.len() - 1 - n]);
                    }
                    "mul" | "add" => {
                        let (b, a) = (stack.pop().unwrap(), stack.pop().unwrap());
                        stack.push(if word == "mul" { a * b } else { a + b });
                    }
                    "roll" => {
                        let (j, n) = (stack.pop().unwrap() as usize, stack.pop().unwrap() as usize);
                        let at = stack.len() - n;
                        stack[at..].rotate_right(j);
                    }
                    "pop" => {
                        stack.pop();
                    }
                    v => stack.push(v.parse().unwrap()),
                }
            }
            stack
        };
        let out = run(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.2]);
        for (got, want) in out.iter().zip([0.15, 0.75, 0.35, 0.55]) {
            assert!((got - want).abs() < 1e-9, "{out:?}");
        }
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn a_layout_with_marks_makes_a_valid_file() {
        let s = gradient(1, 1);
        let setup = PageSetup {
            corner_marks: true,
            center_marks: true,
            registration_marks: true,
            color_bars: true,
            labels: true,
            description: true,
            bleed: 9.0,
            border: 1.0,
            scale_mode: ScaleMode::Fit,
            background: [1, 2, 3],
            ..PageSetup::default()
        };
        let text = PageText { label: "Bild — ä".into(), description: "Zeile 1\nZeile 2".into() };
        for (space, bars) in [(Space::Rgb, Bars::Rgb), (Space::Cmyk, Bars::Cmyk), (Space::Gray, Bars::Gray)] {
            let l = single(&setup, &Art::new(1, 1, 300.0), Info { text: &text, bars }).unwrap();
            let raster = match space {
                Space::Cmyk => Raster::from_inks(1, 1, space.clone(), &[9, 8, 7, 6]),
                _ => Raster::from_surface(&s, space.clone(), None),
            };
            let data = write(&l.pages, &[raster], &options(space)).unwrap();
            let r = Reader::new(&data);
            let c = r.content(&r.pages()[0]);
            assert!(c.matches("\nf\n").count() >= 13 && c.matches("\nS\n").count() >= 2);
            assert!(!c.contains("NaN") && !c.contains("inf"));
        }
    }

    #[test]
    fn wrong_pages_give_errors() {
        let s = gradient(4, 4);
        let raster = || [Raster::from_surface(&s, Space::Rgb, None)];
        let dst = Rect::new(0.0, 0.0, 9.0, 9.0);
        assert!(write(&[], &raster(), &options(Space::Rgb)).is_err());
        for p in [
            Placed { image: 1, ..placed((4, 4), dst) },
            placed((5, 4), dst),
            placed((0, 4), dst),
            Placed { src: PxRect::new(u32::MAX, 0, 2, 2), ..placed((4, 4), dst) },
        ] {
            assert!(write(&[page_with(9.0, 9.0, vec![p], Vec::new())], &raster(), &options(Space::Rgb)).is_err());
        }
        assert!(write(&[page_with(f64::NAN, 9.0, Vec::new(), Vec::new())], &raster(), &options(Space::Rgb)).is_err());
        assert!(write(&[page_with(0.0, 9.0, Vec::new(), Vec::new())], &raster(), &options(Space::Rgb)).is_err());
        // An image outside of its clip area is not in the file.
        let hidden = Placed { clip: Rect::new(20.0, 20.0, 5.0, 5.0), ..placed((4, 4), dst) };
        let data = write(&[page_with(30.0, 30.0, vec![hidden], Vec::new())], &raster(), &options(Space::Rgb)).unwrap();
        let r = Reader::new(&data);
        assert!(r.images(&r.pages()[0]).is_empty());
    }
}
