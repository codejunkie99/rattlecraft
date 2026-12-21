//! Color separations: one plate for each ink, halftone screens and the total ink coverage.

use std::f64::consts::PI;
use std::sync::LazyLock;

use rayon::prelude::*;

use super::output::InkImage;
use super::raster::{Ink, Raster, Space};
use super::setup::{PageSetup, PaperSize, ScaleMode};
use super::shape::PxRect;
use super::stream::{RowFilter, Rows, zlib_rows};
use crate::rt_core::raster::Surface;
use crate::studio5::zip::crc32;

/// The largest number of device pixels in one plate.
const MAX_DEVICE_PIXELS: u64 = 1_500_000_000;
/// Cells of the threshold table along each axis.
const SIDE: usize = 256;

super::paper::keyed_enum!(
    /// The shape of the halftone dots. The formulas are the spot functions of the PDF standard.
    DotShape {
        /// Round in light and dark areas, square at 50 percent.
        Round = "round",
        Ellipse = "ellipse",
        Line = "line",
        Square = "square",
        Diamond = "diamond",
        Cross = "cross",
    }
);

impl DotShape {
    /// The order in which a cell fills with ink. `x` and `y` are from -1 to 1. The place with
    /// the largest value gets ink first.
    fn value(self, x: f64, y: f64) -> f64 {
        let (x, y) = (x.abs(), y.abs());
        let euclid = |x: f64, y: f64| (x - 1.0).powi(2) + (y - 1.0).powi(2) - 1.0;
        match self {
            DotShape::Round if x + y <= 1.0 => 1.0 - x * x - y * y,
            DotShape::Round => euclid(x, y),
            DotShape::Ellipse => {
                let w = 3.0 * x + 4.0 * y - 3.0;
                if w < 0.0 {
                    1.0 - (x * x + (y / 0.75).powi(2)) / 4.0
                } else if w > 1.0 {
                    ((1.0 - x).powi(2) + ((1.0 - y) / 0.75).powi(2)) / 4.0 - 1.0
                } else {
                    0.5 - w
                }
            }
            DotShape::Line => -y,
            DotShape::Square => -x.max(y),
            DotShape::Diamond if x + y <= 0.75 => 1.0 - x * x - y * y,
            DotShape::Diamond if x + y <= 1.23 => 1.0 - (0.85 * x + y),
            DotShape::Diamond => euclid(x, y),
            DotShape::Cross => -x.min(y),
        }
    }

    /// The rank of each place in a cell, from 0 (first ink) to 65535. All ranks are different,
    /// so an amount of ink of n percent covers n percent of the cell for each shape.
    fn ranks(self) -> &'static [u16] {
        static TABLES: LazyLock<Vec<Vec<u16>>> = LazyLock::new(|| DotShape::ALL.iter().map(|s| rank_table(*s)).collect());
        &TABLES[self as usize]
    }
}

fn rank_table(shape: DotShape) -> Vec<u16> {
    let at = |i: usize| (i as f64 + 0.5) * 2.0 / SIDE as f64 - 1.0;
    let mut order: Vec<(f64, u32, u32)> = (0..SIDE * SIDE)
        .map(|i| {
            // Places with the same value get their rank in a mixed order. A sorted order would
            // move the dot to one side.
            let mix = (i as u32).wrapping_mul(0x9E37_79B1).rotate_left(13).wrapping_mul(0x85EB_CA6B);
            // Rounding makes mirrored places equal.
            ((shape.value(at(i % SIDE), at(i / SIDE)) * 1e9).round(), mix, i as u32)
        })
        .collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut ranks = vec![0u16; SIDE * SIDE];
    for (rank, (_, _, i)) in order.iter().enumerate() {
        ranks[*i as usize] = rank as u16;
    }
    ranks
}

/// The halftone screen of one ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Lines for each inch.
    pub frequency: f64,
    /// Degrees, counterclockwise.
    pub angle: f64,
    pub shape: DotShape,
}

impl Screen {
    /// The usual angles keep the dots of the inks apart.
    pub fn default_angle(ink: &str) -> f64 {
        match ink {
            "Cyan" => 15.0,
            "Magenta" => 75.0,
            "Yellow" => 0.0,
            _ => 45.0,
        }
    }
}

/// The setup for plates: the page has the size of the image and all marks.
pub fn plate_setup() -> PageSetup {
    PageSetup {
        paper: PaperSize::Image,
        margins: Default::default(),
        scale_mode: ScaleMode::PrintSize,
        registration_marks: true,
        corner_marks: true,
        color_bars: true,
        labels: true,
        ..PageSetup::default()
    }
}

/// One ink as a gray image. Black is full ink.
pub fn plate(image: &InkImage, ink: usize) -> Raster<'_> {
    Raster::plate(image.w, image.h, image.inks.len(), ink, &image.data)
}

/// One ink as a 1-bit image at the resolution of the output device. A zero bit is ink.
/// `size` is the size of the image in inches. The pixels are made when they are read.
pub fn halftone(image: &InkImage, ink: usize, size: (f64, f64), device_ppi: f64, screen: Screen) -> Result<Raster<'_>, String> {
    let side = |inches: f64| (inches * device_ppi).round().max(1.0);
    let (dw, dh) = (side(size.0), side(size.1));
    if !(dw.is_finite() && dh.is_finite()) || dw * dh > MAX_DEVICE_PIXELS as f64 || dw > 1e6 || dh > 1e6 {
        return Err(format!("The plate has {dw:.0} x {dh:.0} device pixels. The limit is {MAX_DEVICE_PIXELS} pixels. Use a lower device resolution"));
    }
    if !(screen.frequency >= 1.0 && screen.frequency * 2.0 <= device_ppi && screen.angle.is_finite()) {
        return Err(format!("The screen frequency must be from 1 to {} lines per inch for this device", device_ppi / 2.0));
    }
    let (dw, dh) = (dw as u32, dh as u32);
    let ranks = screen.shape.ranks();
    let channels = image.inks.len();
    let columns: Vec<usize> =
        (0..dw).map(|x| (((x as f64 + 0.5) * image.w as f64 / dw as f64) as usize).min(image.w as usize - 1) * channels + ink).collect();
    let (sin, cos) = (screen.angle * PI / 180.0).sin_cos();
    let step = screen.frequency / device_ppi;
    // The position in the cell is a fraction with 32 bits. Whole cells fall away by overflow.
    let fraction = |v: f64| ((v - v.floor()) * 4_294_967_296.0) as u64 as u32;
    let (du, dv) = (fraction(cos * step), fraction(sin * step));
    let read = move |r: PxRect| {
        let bytes = (r.w as usize).div_ceil(8);
        let mut out = vec![0xFFu8; bytes * r.h as usize];
        for (line, y) in out.chunks_exact_mut(bytes.max(1)).zip(r.y..r.y + r.h) {
            let row = ((y as f64 + 0.5) * image.h as f64 / dh as f64) as usize;
            let row = row.min(image.h as usize - 1) * image.w as usize * channels;
            let (px, py) = (r.x as f64 + 0.5, y as f64 + 0.5);
            // The y axis goes down, so a positive angle turns the screen counterclockwise.
            let mut u = fraction((px * cos - py * sin) * step);
            let mut v = fraction((px * sin + py * cos) * step);
            for (i, column) in columns[r.x as usize..(r.x + r.w) as usize].iter().enumerate() {
                let amount = image.data[row + column] as u32;
                // 255 becomes 65536, which is above each rank.
                let amount = amount * 257 + (amount >> 7);
                let place = (v >> 24) as usize * SIDE + (u >> 24) as usize;
                if amount > ranks[place] as u32 {
                    line[i / 8] &= !(0x80 >> (i % 8));
                }
                u = u.wrapping_add(du);
                v = v.wrapping_add(dv);
            }
        }
        out
    };
    Ok(Raster { w: dw, h: dh, bits: 1, space: Space::Gray, read: Box::new(read), alpha: None })
}

/// Inverts and mirrors a gray image for film.
pub fn film<'a>(raster: Raster<'a>, negative: bool, mirrored: bool) -> Raster<'a> {
    if !negative && !mirrored {
        return raster;
    }
    let Raster { w, h, bits, space, read, alpha } = raster;
    let read = move |r: PxRect| {
        let source = if mirrored { PxRect::new(w - r.x - r.w, r.y, r.w, r.h) } else { r };
        let mut data = read(source);
        let bytes = (r.w as usize * bits as usize).div_ceil(8);
        for line in data.chunks_exact_mut(bytes.max(1)) {
            if mirrored && bits == 1 {
                let bit = |l: &[u8], i: usize| l[i / 8] >> (7 - i % 8) & 1;
                let old = line.to_vec();
                line.fill(0);
                for i in 0..r.w as usize {
                    line[i / 8] |= bit(&old, r.w as usize - 1 - i) << (7 - i % 8);
                }
            } else if mirrored {
                line.reverse();
            }
            if negative {
                line.iter_mut().for_each(|b| *b = !*b);
            }
        }
        data
    };
    Raster { w, h, bits, space, read: Box::new(read), alpha }
}

/// A gray PNG file with 1 or 8 bits and the resolution of the image.
pub fn png(raster: &Raster, ppi: f64, title: &str) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let head = [&raster.w.to_be_bytes()[..], &raster.h.to_be_bytes(), &[raster.bits, 0, 0, 0, 0]].concat();
    chunk(b"IHDR", &head);
    let per_meter = (ppi / 0.0254).round().clamp(1.0, 2e9) as u32;
    chunk(b"pHYs", &[&per_meter.to_be_bytes()[..], &per_meter.to_be_bytes(), &[1]].concat());
    if !title.is_empty() {
        chunk(b"iTXt", &[b"Title\0\0\0\0\0", title.as_bytes()].concat());
    }
    let filter = if raster.bits == 1 { RowFilter::Zero } else { RowFilter::Best };
    let rows = Rows { count: raster.h, bytes: raster.row_bytes(raster.w), step: 1, filter };
    let data = zlib_rows(rows, &|r| (raster.read)(PxRect::new(0, r.start, raster.w, r.end - r.start)));
    // A chunk has a 31-bit length. Smaller chunks also help readers that need little memory.
    data.chunks(1 << 24).for_each(|part| chunk(b"IDAT", part));
    chunk(b"IEND", &[]);
    out
}

/// A gray baseline TIFF file with 1 or 8 bits and PackBits compression.
pub fn tiff(raster: &Raster, ppi: f64, title: &str) -> Result<Vec<u8>, String> {
    let bytes = raster.row_bytes(raster.w);
    let per_strip = (65536 / bytes.max(1)).clamp(1, 1 << 16) as u32;
    let strips: Vec<Vec<u8>> = (0..raster.h.div_ceil(per_strip))
        .into_par_iter()
        .map(|i| {
            let y = i * per_strip;
            let data = (raster.read)(PxRect::new(0, y, raster.w, per_strip.min(raster.h - y)));
            let mut out = Vec::new();
            data.chunks(bytes.max(1)).for_each(|row| pack_bits(row, &mut out));
            out
        })
        .collect();
    let total: u64 = strips.iter().map(|s| s.len() as u64).sum();
    if total > 4_000_000_000 {
        return Err("The plate is larger than 4 GB. TIFF cannot store it".into());
    }
    let mut out = b"II*\0\0\0\0\0".to_vec();
    let mut offsets = Vec::with_capacity(strips.len());
    let counts: Vec<u32> = strips.iter().map(|s| s.len() as u32).collect();
    for s in &strips {
        offsets.push(out.len() as u32);
        out.extend_from_slice(s);
    }
    let words = |v: &[u32]| v.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>();
    let ratio = words(&[(ppi * 1000.0).round().clamp(1.0, 4e9) as u32, 1000]);
    let mut text = title.replace('\0', "").into_bytes();
    text.push(0);
    // Tag, type (2 text, 3 short, 4 long, 5 ratio), count, data.
    let entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (256, 4, 1, words(&[raster.w])),
        (257, 4, 1, words(&[raster.h])),
        (258, 3, 1, words(&[raster.bits as u32])),
        (259, 3, 1, words(&[32773])),
        (262, 3, 1, words(&[1])),
        (270, 2, text.len() as u32, text),
        (273, 4, offsets.len() as u32, words(&offsets)),
        (277, 3, 1, words(&[1])),
        (278, 4, 1, words(&[per_strip])),
        (279, 4, counts.len() as u32, words(&counts)),
        (282, 5, 1, ratio.clone()),
        (283, 5, 1, ratio),
        (296, 3, 1, words(&[2])),
    ];
    let mut directory = (entries.len() as u16).to_le_bytes().to_vec();
    for (tag, kind, count, data) in entries {
        directory.extend_from_slice(&tag.to_le_bytes());
        directory.extend_from_slice(&kind.to_le_bytes());
        directory.extend_from_slice(&count.to_le_bytes());
        if data.len() <= 4 {
            let mut inline = data;
            inline.resize(4, 0);
            directory.extend_from_slice(&inline);
        } else {
            out.resize(out.len().next_multiple_of(2), 0);
            directory.extend_from_slice(&(out.len() as u32).to_le_bytes());
            out.extend_from_slice(&data);
        }
    }
    directory.extend_from_slice(&[0; 4]);
    out.resize(out.len().next_multiple_of(2), 0);
    let start = (out.len() as u32).to_le_bytes();
    out[4..8].copy_from_slice(&start);
    out.extend_from_slice(&directory);
    Ok(out)
}

/// The run-length compression of TIFF. Runs do not cross the end of a row.
fn pack_bits(row: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    let run_at = |i: usize| row[i..].iter().take(128).take_while(|b| **b == row[i]).count();
    while i < row.len() {
        let run = run_at(i);
        if run >= 3 {
            out.extend_from_slice(&[(257 - run) as u8, row[i]]);
            i += run;
            continue;
        }
        let start = i;
        while i < row.len() && i - start < 128 && run_at(i) < 3 {
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&row[start..i]);
    }
}

/// The total amount of ink on the paper.
pub struct Coverage {
    /// The limit in percent, for example 300.
    pub limit: f64,
    /// Largest and average sum of all inks in percent.
    pub max: f64,
    pub mean: f64,
    /// The first pixel with the largest sum.
    pub max_at: (u32, u32),
    /// Pixels above the limit in percent of all pixels.
    pub over: f64,
    pub over_pixels: u64,
    /// Average amount of each ink in percent.
    pub inks: Vec<(String, f64)>,
    /// Gray shows the sum of the inks. Red marks the pixels above the limit.
    pub map: Surface,
}

pub fn coverage(image: &InkImage, limit: f64) -> Coverage {
    let n = image.inks.len();
    let threshold = (limit * 255.0 / 100.0).round() as u32;
    let full = (n * 255) as u32;
    let mut map = Surface::blank(image.w, image.h);
    let w = image.w as usize;
    type Row = (u64, u64, u32, usize, Vec<u64>);
    let rows: Vec<Row> = map
        .data
        .par_chunks_mut(w * 4)
        .zip(image.data.par_chunks(w * n))
        .map(|(out, src)| {
            let mut row: Row = (0, 0, 0, 0, vec![0; n]);
            for (x, (o, p)) in out.chunks_exact_mut(4).zip(src.chunks_exact(n)).enumerate() {
                let sum: u32 = p.iter().map(|v| *v as u32).sum();
                row.0 += sum as u64;
                row.4.iter_mut().zip(p).for_each(|(t, v)| *t += *v as u64);
                if sum > row.2 {
                    (row.2, row.3) = (sum, x);
                }
                let gray = 255 - (sum * 255 / full) as u8;
                let over = sum > threshold;
                row.1 += over as u64;
                o.copy_from_slice(&if over { [230, 30, 30, 255] } else { [gray, gray, gray, 255] });
            }
            row
        })
        .collect();
    let pixels = (image.w as f64 * image.h as f64).max(1.0);
    let percent = |v: f64| v / 255.0 * 100.0;
    let sum: u64 = rows.iter().map(|r| r.0).sum();
    let over_pixels: u64 = rows.iter().map(|r| r.1).sum();
    let (mut max, mut max_at) = (0, (0, 0));
    for (y, r) in rows.iter().enumerate() {
        if r.2 > max {
            (max, max_at) = (r.2, (r.3 as u32, y as u32));
        }
    }
    let ink = |i: usize| percent(rows.iter().map(|r| r.4[i]).sum::<u64>() as f64 / pixels);
    Coverage {
        limit,
        max: percent(max as f64),
        mean: percent(sum as f64 / pixels),
        max_at,
        over: over_pixels as f64 / pixels * 100.0,
        over_pixels,
        inks: image.inks.iter().enumerate().map(|(i, k)| (k.name.clone(), ink(i))).collect(),
        map,
    }
}

/// The inks as a screen image. `visible` switches each ink on or off. One visible ink shows
/// as gray, as in the channel view of a plate.
pub fn ink_view(image: &InkImage, visible: &[bool]) -> Surface {
    let on: Vec<(usize, &Ink)> = image.inks.iter().enumerate().filter(|(i, _)| visible.get(*i).copied().unwrap_or(false)).collect();
    let mut out = Surface::blank(image.w, image.h);
    let n = image.inks.len();
    out.data.par_chunks_mut(4).zip(image.data.par_chunks(n)).for_each(|(o, p)| {
        let rgb = if let [(i, _)] = on[..] {
            [255 - p[i]; 3]
        } else {
            let mut cmyk = [0.0f64; 4];
            for (i, ink) in &on {
                (0..4).for_each(|c| cmyk[c] += ink.cmyk[c] * p[*i] as f64 / 255.0);
            }
            let [c, m, y, k] = cmyk.map(|v| 1.0 - v.min(1.0));
            [c, m, y].map(|v| (v * k * 255.0 + 0.5) as u8)
        };
        o.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    });
    out
}
