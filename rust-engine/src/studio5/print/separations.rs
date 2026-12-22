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

#[cfg(test)]
mod tests {
    use super::*;

    fn inks(w: u32, h: u32, data: &[u8]) -> InkImage {
        let n = data.len() / (w * h) as usize;
        InkImage { w, h, inks: Ink::process().into_iter().take(n).collect(), data: data.to_vec() }
    }

    fn all(r: &Raster) -> Vec<u8> {
        (r.read)(PxRect::new(0, 0, r.w, r.h))
    }

    /// The part of the pixels that have ink.
    fn tint(r: &Raster) -> f64 {
        let bytes = r.row_bytes(r.w);
        let black: u32 = all(r).chunks(bytes).map(|l| (0..r.w as usize).filter(|i| l[i / 8] >> (7 - i % 8) & 1 == 0).count() as u32).sum();
        black as f64 / (r.w as f64 * r.h as f64)
    }

    #[test]
    fn each_dot_shape_uses_each_rank_one_time() {
        for s in DotShape::ALL {
            let mut r = s.ranks().to_vec();
            r.sort_unstable();
            assert!(r.iter().enumerate().all(|(i, v)| i == *v as usize), "{}", s.key());
        }
    }

    #[test]
    fn a_tint_covers_the_same_part_of_the_paper() {
        for shape in DotShape::ALL {
            for v in [0u8, 1, 26, 64, 128, 200, 254, 255] {
                let image = inks(1, 1, &[v]);
                let r = halftone(&image, 0, (1.0, 1.0), 1200.0, Screen { frequency: 85.0, angle: 15.0, shape: *shape }).unwrap();
                assert_eq!((r.w, r.h, r.bits), (1200, 1200, 1));
                let (is, wanted) = (tint(&r), v as f64 / 255.0);
                assert!((is - wanted).abs() < 0.004, "{} {v}: {is} {wanted}", shape.key());
                assert!(v != 0 || is == 0.0, "paper stays free");
                assert!(v != 255 || is == 1.0, "full ink has no holes");
            }
        }
    }

    #[test]
    fn a_screen_without_an_angle_repeats_after_one_cell() {
        let image = inks(1, 1, &[90]);
        let r = halftone(&image, 0, (0.5, 0.5), 1000.0, Screen { frequency: 100.0, angle: 0.0, shape: DotShape::Round }).unwrap();
        let data = all(&r);
        let bytes = r.row_bytes(r.w);
        let ink = |x: usize, y: usize| data[y * bytes + x / 8] >> (7 - x % 8) & 1 == 0;
        for y in 0..480 {
            for x in 0..480 {
                assert_eq!(ink(x, y), ink(x + 10, y));
                assert_eq!(ink(x, y), ink(x, y + 10));
            }
        }
        // More ink only adds black pixels.
        let more = inks(1, 1, &[140]);
        let m = all(&halftone(&more, 0, (0.5, 0.5), 1000.0, Screen { frequency: 100.0, angle: 0.0, shape: DotShape::Round }).unwrap());
        assert!(data.iter().zip(&m).all(|(a, b)| b & !a == 0));
    }

    #[test]
    fn a_part_of_a_plate_has_the_same_pixels() {
        let image = inks(3, 2, &[0, 60, 120, 180, 240, 255]);
        let r = halftone(&image, 0, (0.2, 0.1), 600.0, Screen { frequency: 71.0, angle: 45.0, shape: DotShape::Ellipse }).unwrap();
        let bytes = r.row_bytes(r.w);
        let whole = all(&r);
        let part = (r.read)(PxRect::new(0, 17, r.w, 9));
        assert_eq!(part, whole[17 * bytes..26 * bytes]);
    }

    #[test]
    fn impossible_screens_give_errors() {
        let image = inks(1, 1, &[90]);
        let ok = Screen { frequency: 100.0, angle: 0.0, shape: DotShape::Round };
        for (size, ppi, s) in [
            ((1.0, 1.0), 150.0, ok),
            ((1.0, 1.0), 1200.0, Screen { frequency: 0.0, ..ok }),
            ((1.0, 1.0), 1200.0, Screen { frequency: f64::NAN, ..ok }),
            ((1.0, 1.0), 1200.0, Screen { angle: f64::INFINITY, ..ok }),
            ((1000.0, 1000.0), 2400.0, ok),
            ((f64::NAN, 1.0), f64::NAN, ok),
        ] {
            assert!(halftone(&image, 0, size, ppi, s).is_err());
        }
    }

    #[test]
    fn plates_and_films_have_known_pixels() {
        let image = inks(3, 1, &[0, 10, 0, 0, 255, 20, 0, 0, 100, 30, 0, 0]);
        assert_eq!(all(&plate(&image, 0)), [255, 0, 155]);
        assert_eq!(all(&plate(&image, 1)), [245, 235, 225]);
        assert_eq!(all(&film(plate(&image, 0), true, false)), [0, 255, 100]);
        assert_eq!(all(&film(plate(&image, 0), false, true)), [155, 0, 255]);
        let bits = |data: Vec<u8>| Raster { w: 10, h: 1, bits: 1, space: Space::Gray, read: Box::new(move |_| data.clone()), alpha: None };
        assert_eq!(all(&film(bits(vec![0b1100_0000, 0b0100_0000]), false, true)), [0b1000_0000, 0b1100_0000]);
        let negative = all(&film(bits(vec![0b1100_0000, 0b0100_0000]), true, false));
        assert_eq!((negative[0], negative[1] & 0b1100_0000), (0b0011_1111, 0b1000_0000));
    }

    #[test]
    fn plate_files_open_in_another_decoder() {
        let data: Vec<u8> = (0..70 * 50).map(|i| if i % 70 < 30 { 7 } else { (i * i % 251) as u8 }).collect();
        let image = inks(70, 50, &data);
        let gray = plate(&image, 0);
        let screen = Screen { frequency: 60.0, angle: 45.0, shape: DotShape::Diamond };
        let one = halftone(&image, 0, (0.7, 0.5), 300.0, screen).unwrap();
        for r in [&gray, &one] {
            let raw = all(r);
            let bytes = r.row_bytes(r.w);
            let wanted: Vec<u8> = raw
                .chunks(bytes)
                .flat_map(|l| (0..r.w as usize).map(|i| if r.bits == 8 { l[i] } else { (l[i / 8] >> (7 - i % 8) & 1) * 255 }).collect::<Vec<_>>())
                .collect();
            let files = [(png(r, 300.0, "Cyan ä"), image::ImageFormat::Png), (tiff(r, 300.0, "Cyan ä").unwrap(), image::ImageFormat::Tiff)];
            for (data, kind) in files {
                let i = image::load_from_memory_with_format(&data, kind).unwrap().to_luma8();
                assert_eq!((i.width(), i.height()), (r.w, r.h));
                assert!(i.as_raw() == &wanted, "{kind:?} with {} bits", r.bits);
            }
        }
        // 300 pixels per inch are 11811 pixels per meter.
        let p = png(&gray, 300.0, "");
        let at = p.windows(4).position(|w| w == b"pHYs").unwrap();
        assert_eq!(p[at + 4..at + 13], [0, 0, 0x2E, 0x23, 0, 0, 0x2E, 0x23, 1]);
    }

    #[test]
    fn run_lengths_follow_the_tiff_standard() {
        // The example of the TIFF 6.0 specification, section 9.
        let row = b"\xAA\xAA\xAA\x80\x00\x2A\xAA\xAA\xAA\xAA\x80\x00\x2A\x22\xAA\xAA\xAA\xAA\xAA\xAA\xAA\xAA\xAA\xAA";
        let mut out = Vec::new();
        pack_bits(row, &mut out);
        assert_eq!(out, b"\xFE\xAA\x02\x80\x00\x2A\xFD\xAA\x03\x80\x00\x2A\x22\xF7\xAA");
        for n in [1usize, 2, 3, 127, 128, 129, 300] {
            for row in [vec![5u8; n], (0..n).map(|i| i as u8).collect(), (0..n).map(|i| (i / 2) as u8).collect()] {
                let (mut packed, mut back, mut i) = (Vec::new(), Vec::new(), 0);
                pack_bits(&row, &mut packed);
                while i < packed.len() {
                    let c = packed[i] as i8 as i32;
                    if c >= 0 {
                        back.extend_from_slice(&packed[i + 1..i + 2 + c as usize]);
                        i += 2 + c as usize;
                    } else {
                        back.extend(std::iter::repeat_n(packed[i + 1], (1 - c) as usize));
                        i += 2;
                    }
                }
                assert_eq!(back, row);
            }
        }
    }

    #[test]
    fn the_ink_sum_has_known_values() {
        let image = inks(2, 2, &[0, 0, 0, 0, 255, 255, 255, 255, 51, 0, 0, 0, 255, 255, 255, 0]);
        let c = coverage(&image, 300.0);
        assert_eq!((c.max, c.max_at, c.over_pixels, c.over), (400.0, (1, 0), 1, 25.0));
        assert!((c.mean - (400.0 + 20.0 + 300.0) / 4.0).abs() < 1e-9);
        assert!((c.inks[0].1 - 55.0).abs() < 1e-9 && (c.inks[3].1 - 25.0).abs() < 1e-9);
        assert_eq!(c.map.data[..4], [255, 255, 255, 255]);
        assert_eq!(c.map.data[4..8], [230, 30, 30, 255]);
        assert_eq!(c.map.data[12], 255 - (765 * 255 / 1020) as u8);
        assert_eq!(coverage(&image, 299.0).over_pixels, 2);
        assert_eq!(coverage(&image, 400.0).over_pixels, 0);
    }

    #[test]
    fn the_ink_view_shows_the_chosen_inks() {
        let image = inks(1, 1, &[255, 0, 0, 102]);
        let px = |on: [bool; 4]| ink_view(&image, &on).data[..3].to_vec();
        assert_eq!(px([true, false, false, false]), [0, 0, 0], "one ink shows as gray");
        assert_eq!(px([false, false, false, true]), [153, 153, 153]);
        assert_eq!(px([true, true, true, false]), [0, 255, 255]);
        assert_eq!(px([false; 4]), [255, 255, 255]);
        assert_eq!(px([true; 4]), [0, 153, 153]);
    }
}
