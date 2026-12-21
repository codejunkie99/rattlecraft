//! Pixel and mask sources with content hashes for each tile.

use std::sync::{Arc, OnceLock};

use super::buffer::{LINEAR_OF_U8, Rect, load_u8, tile_rect, u16_to_unit};
use super::hash::Hasher;
use super::math::{mn, mx};
use crate::rt_core::raster::Surface;

/// What a tile contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Each value is 0.
    Empty,
    /// Each value is 1, and the source covers the complete tile.
    Full,
    Mixed,
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub key: u128,
    pub level: Level,
}

pub const EMPTY_CELL: Cell = Cell { key: 1, level: Level::Empty };

/// Values that are computed at most one time for each tile. All threads share them.
pub struct Grid<T> {
    tiles: Rect,
    cells: Vec<OnceLock<T>>,
}

impl<T: Copy> Grid<T> {
    pub fn new(tiles: Rect) -> Self {
        Self { tiles, cells: (0..tiles.area()).map(|_| OnceLock::new()).collect() }
    }

    /// `None` outside the grid.
    pub fn get(&self, tx: i32, ty: i32, f: impl FnOnce() -> T) -> Option<T> {
        let t = &self.tiles;
        if tx < t.x0 || ty < t.y0 || tx >= t.x1 || ty >= t.y1 {
            return None;
        }
        let i = (ty - t.y0) as usize * t.w() + (tx - t.x0) as usize;
        Some(*self.cells[i].get_or_init(f))
    }
}

pub enum Pixels<'a> {
    U8(&'a [u8]),
    F32(&'a [f32]),
    /// An image that the scene builder made.
    Own(Arc<Surface>),
}

/// The largest color value of a 32-bit document. Larger values overflow in products.
const MAX_VALUE: f32 = 1e9;

/// Straight pixels of a layer at a position in the document.
pub struct PixelSource<'a> {
    px: Pixels<'a>,
    w: usize,
    pub rect: Rect,
    linear: bool,
    cells: Grid<Cell>,
    alpha: Grid<u128>,
}

impl<'a> PixelSource<'a> {
    /// `need` is the part of the document that the caller can read.
    pub fn new(px: Pixels<'a>, w: u32, h: u32, x: i32, y: i32, linear: bool, need: Rect) -> Self {
        let count = w as usize * h as usize;
        let complete = match &px {
            Pixels::U8(d) => d.len() >= count * 4,
            Pixels::F32(d) => d.len() >= count * 4,
            Pixels::Own(s) => s.data.len() >= count * 4,
        };
        // A position far outside each possible document could overflow the coordinates.
        const FAR: i32 = 1 << 24;
        let valid = complete && w > 0 && h > 0 && x.unsigned_abs() < FAR as u32 && y.unsigned_abs() < FAR as u32 && w < FAR as u32 && h < FAR as u32;
        let rect = if valid { Rect::new(x, y, x + w as i32, y + h as i32) } else { Rect::EMPTY };
        let tiles = rect.intersect(&need).tiles();
        Self { px, w: w as usize, rect, linear, cells: Grid::new(tiles), alpha: Grid::new(tiles) }
    }

    fn row_u8(&self, y: i32, x0: i32, x1: i32) -> Option<&[[u8; 4]]> {
        let data: &[u8] = match &self.px {
            Pixels::U8(d) => d,
            Pixels::Own(s) => &s.data,
            Pixels::F32(_) => return None,
        };
        let o = (y - self.rect.y0) as usize * self.w;
        Some(&data.as_chunks::<4>().0[o + (x0 - self.rect.x0) as usize..o + (x1 - self.rect.x0) as usize])
    }

    fn row_f32(&self, y: i32, x0: i32, x1: i32) -> &[f32] {
        let Pixels::F32(d) = &self.px else { return &[] };
        let o = (y - self.rect.y0) as usize * self.w;
        &d[(o + (x0 - self.rect.x0) as usize) * 4..(o + (x1 - self.rect.x0) as usize) * 4]
    }

    /// The 8-bit pixels of a row part inside the source, if no conversion is necessary.
    pub fn direct(&self, y: i32, x0: i32, x1: i32) -> Option<&[[u8; 4]]> {
        if self.linear { None } else { self.row_u8(y, x0, x1) }
    }

    /// The hash and the level of one tile.
    pub fn cell(&self, tx: i32, ty: i32) -> Cell {
        self.cells.get(tx, ty, || self.scan(tx, ty)).unwrap_or(EMPTY_CELL)
    }

    fn scan(&self, tx: i32, ty: i32) -> Cell {
        let tile = tile_rect(tx, ty);
        let r = tile.intersect(&self.rect);
        if r.is_empty() {
            return EMPTY_CELL;
        }
        let mut h = Hasher::new(0x5058);
        for v in [r.x0 - tile.x0, r.y0 - tile.y0, r.x1 - tile.x0, r.y1 - tile.y0] {
            h.word(v as u64);
        }
        let (mut all, mut any) = (true, false);
        for y in r.y0..r.y1 {
            if let Some(px) = self.row_u8(y, r.x0, r.x1) {
                h.bytes(px.as_flattened());
                let (mut and, mut or) = (u32::MAX, 0u32);
                for p in px {
                    let v = u32::from_le_bytes(*p);
                    and &= v;
                    or |= v;
                }
                all &= and >> 24 == 255;
                any |= or >> 24 != 0;
            } else {
                let px = self.row_f32(y, r.x0, r.x1);
                h.floats(px);
                for p in px.as_chunks::<4>().0 {
                    all &= p[3] >= 1.0;
                    any |= p[3] > 0.0;
                }
            }
        }
        if !any {
            return EMPTY_CELL;
        }
        Cell { key: h.finish(), level: if all && r == tile { Level::Full } else { Level::Mixed } }
    }

    /// A hash that depends only on the alpha values. An edit that changes only colors keeps
    /// the shadows and glows valid.
    pub fn alpha_key(&self, tx: i32, ty: i32) -> (u128, Level) {
        let cell = self.cell(tx, ty);
        let key = match cell.level {
            Level::Empty => 1,
            Level::Full => 2,
            Level::Mixed => self
                .alpha
                .get(tx, ty, || {
                    let tile = tile_rect(tx, ty);
                    let r = tile.intersect(&self.rect);
                    let mut h = Hasher::new(0x414C);
                    for v in [r.x0 - tile.x0, r.y0 - tile.y0, r.x1 - tile.x0, r.y1 - tile.y0] {
                        h.word(v as u64);
                    }
                    let mut bytes = [0u8; 128];
                    let mut wide = [0f32; 128];
                    for y in r.y0..r.y1 {
                        if let Some(px) = self.row_u8(y, r.x0, r.x1) {
                            for (b, p) in bytes.iter_mut().zip(px) {
                                *b = p[3];
                            }
                            h.bytes(&bytes[..px.len()]);
                        } else {
                            let px = self.row_f32(y, r.x0, r.x1).as_chunks::<4>().0;
                            for (b, p) in wide.iter_mut().zip(px) {
                                *b = p[3];
                            }
                            h.floats(&wide[..px.len()]);
                        }
                    }
                    h.finish()
                })
                .unwrap_or(1),
        };
        (key, cell.level)
    }

    /// Writes straight colors and alpha for a row part. Pixels outside the source are
    /// transparent.
    pub fn load(&self, y: i32, x0: i32, r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32]) {
        let n = a.len();
        let x1 = x0 + n as i32;
        let (s, e) = (x0.max(self.rect.x0), x1.min(self.rect.x1));
        if y < self.rect.y0 || y >= self.rect.y1 || s >= e {
            for c in [r, g, b, a] {
                c.fill(0.0);
            }
            return;
        }
        let (i, j) = ((s - x0) as usize, (e - x0) as usize);
        for c in [&mut *r, &mut *g, &mut *b, &mut *a] {
            c[..i].fill(0.0);
            c[j..].fill(0.0);
        }
        let (r, g, b, a) = (&mut r[i..j], &mut g[i..j], &mut b[i..j], &mut a[i..j]);
        if let Some(px) = self.row_u8(y, s, e) {
            if self.linear {
                let t = &*LINEAR_OF_U8;
                for (i, p) in px.iter().enumerate() {
                    r[i] = t[p[0] as usize];
                    g[i] = t[p[1] as usize];
                    b[i] = t[p[2] as usize];
                    a[i] = p[3] as f32 * (1.0 / 255.0);
                }
            } else {
                load_u8(px, r, g, b, a);
            }
        } else {
            // NaN and negative values become 0. Only a 32-bit document has values above 1.
            let top = if self.linear { MAX_VALUE } else { 1.0 };
            let c = |v: f32| mn(if v > 0.0 { v } else { 0.0 }, top);
            for (i, p) in self.row_f32(y, s, e).as_chunks::<4>().0.iter().enumerate() {
                r[i] = c(p[0]);
                g[i] = c(p[1]);
                b[i] = c(p[2]);
                a[i] = mn(if p[3] > 0.0 { p[3] } else { 0.0 }, 1.0);
            }
        }
    }

    /// Multiplies `a` with the alpha of a row part.
    pub fn mul_alpha(&self, y: i32, x0: i32, a: &mut [f32]) {
        let x1 = x0 + a.len() as i32;
        let (s, e) = (x0.max(self.rect.x0), x1.min(self.rect.x1));
        if y < self.rect.y0 || y >= self.rect.y1 || s >= e {
            a.fill(0.0);
            return;
        }
        let (i, j) = ((s - x0) as usize, (e - x0) as usize);
        a[..i].fill(0.0);
        a[j..].fill(0.0);
        if let Some(px) = self.row_u8(y, s, e) {
            for (v, p) in a[i..j].iter_mut().zip(px) {
                *v *= (u32::from_le_bytes(*p) >> 24) as i32 as f32 * (1.0 / 255.0);
            }
        } else {
            for (v, p) in a[i..j].iter_mut().zip(self.row_f32(y, s, e).as_chunks::<4>().0) {
                *v *= mn(if p[3] > 0.0 { p[3] } else { 0.0 }, 1.0);
            }
        }
    }

    /// The smallest rectangle around all pixels that are not transparent.
    pub fn bounds(&self) -> Rect {
        let w = self.rect.w();
        let visible = |y: i32, x: usize| match self.row_u8(y, self.rect.x0, self.rect.x1) {
            Some(px) => px[x][3] != 0,
            None => self.row_f32(y, self.rect.x0, self.rect.x1)[x * 4 + 3] > 0.0,
        };
        let row_visible = |y: i32| match self.row_u8(y, self.rect.x0, self.rect.x1) {
            Some(px) => px.iter().any(|p| p[3] != 0),
            None => self.row_f32(y, self.rect.x0, self.rect.x1).as_chunks::<4>().0.iter().any(|p| p[3] > 0.0),
        };
        let Some(y0) = (self.rect.y0..self.rect.y1).find(|y| row_visible(*y)) else { return Rect::EMPTY };
        let y1 = (y0..self.rect.y1).rev().find(|y| row_visible(*y)).unwrap_or(y0) + 1;
        // Each row only needs a look at the columns outside the current limits.
        let (mut left, mut right) = (w, 0);
        for y in y0..y1 {
            if let Some(x) = (0..left).find(|x| visible(y, *x)) {
                left = x;
            }
            if let Some(x) = (right..w).rev().find(|x| visible(y, *x)) {
                right = x + 1;
            }
        }
        Rect::new(self.rect.x0 + left as i32, y0, self.rect.x0 + right as i32, y1)
    }
}

pub enum MaskData<'a> {
    U8(&'a [u8]),
    /// A mask after the feather.
    Soft(Arc<super::buffer::Plane>),
}

/// A mask in document coordinates. Pixels outside the document have the value of the
/// nearest pixel in the document, so an effect does not see an edge at the canvas.
pub struct MaskSource<'a> {
    data: MaskData<'a>,
    w: i32,
    h: i32,
    doc_w: i32,
    doc_h: i32,
    pub density: f32,
    cells: Grid<Cell>,
}

impl<'a> MaskSource<'a> {
    pub fn new(data: MaskData<'a>, w: u32, h: u32, doc: (i32, i32), density: f32, need: Rect) -> Self {
        let count = w as usize * h as usize;
        let complete = match &data {
            MaskData::U8(d) => d.len() >= count,
            MaskData::Soft(p) => p.data.len() >= count,
        };
        let (w, h) = if complete { (w as i32, h as i32) } else { (0, 0) };
        Self { data, w, h, doc_w: doc.0, doc_h: doc.1, density, cells: Grid::new(need.tiles()) }
    }

    /// Multiplies `a` with the mask values of a row part, without the density.
    fn raw(&self, y: i32, x0: i32, a: &mut [f32]) {
        let y = y.clamp(0, self.doc_h - 1);
        if y >= self.h {
            a.fill(0.0);
            return;
        }
        let o = y as usize * self.w as usize;
        let last = self.doc_w - 1;
        let n = a.len() as i32;
        // The middle part needs no limits.
        let (s, e) = ((-x0).clamp(0, n), (self.doc_w.min(self.w) - x0).clamp(0, n));
        let edge = |x: i32| {
            let x = x.clamp(0, last);
            if x >= self.w {
                0.0
            } else {
                match &self.data {
                    MaskData::U8(d) => d[o + x as usize] as f32 * (1.0 / 255.0),
                    MaskData::Soft(p) => u16_to_unit(p.data[o + x as usize]),
                }
            }
        };
        for i in (0..s).chain(e.max(s)..n) {
            a[i as usize] = edge(x0 + i);
        }
        if s < e {
            let from = o + (x0 + s) as usize;
            let part = &mut a[s as usize..e as usize];
            match &self.data {
                MaskData::U8(d) => {
                    for (v, m) in part.iter_mut().zip(&d[from..]) {
                        *v = *m as i32 as f32 * (1.0 / 255.0);
                    }
                }
                MaskData::Soft(p) => {
                    for (v, m) in part.iter_mut().zip(&p.data[from..]) {
                        *v = u16_to_unit(*m);
                    }
                }
            }
        }
    }

    /// Multiplies `a` with the mask. The density moves the hidden parts toward visible.
    pub fn mul(&self, y: i32, x0: i32, a: &mut [f32]) {
        let mut row = [0f32; 128];
        let d = self.density;
        for (i, part) in a.chunks_mut(128).enumerate() {
            let m = &mut row[..part.len()];
            self.raw(y, x0 + (i * 128) as i32, m);
            for (v, m) in part.iter_mut().zip(m) {
                *v *= 1.0 - d * (1.0 - *m);
            }
        }
    }

    pub fn cell(&self, tx: i32, ty: i32) -> Cell {
        let c = self.cells.get(tx, ty, || {
            let t = tile_rect(tx, ty);
            let mut h = Hasher::new(0x4D41);
            let (mut all, mut any) = (true, false);
            let mut row = [0f32; 128];
            let inside = t.x0 >= 0 && t.y0 >= 0 && t.x1 <= self.w.min(self.doc_w) && t.y1 <= self.h.min(self.doc_h);
            for y in t.y0..t.y1 {
                match &self.data {
                    MaskData::U8(d) if inside => {
                        let o = y as usize * self.w as usize + t.x0 as usize;
                        let part = &d[o..o + 128];
                        h.bytes(part);
                        let (mut and, mut or) = (255u8, 0u8);
                        for v in part {
                            and &= v;
                            or |= v;
                        }
                        all &= and == 255;
                        any |= or != 0;
                    }
                    _ => {
                        self.raw(y, t.x0, &mut row);
                        h.floats(&row);
                        all &= row.iter().all(|v| *v >= 1.0);
                        any |= row.iter().any(|v| *v > 0.0);
                    }
                }
            }
            if all {
                Cell { key: 2, level: Level::Full }
            } else if !any {
                EMPTY_CELL
            } else {
                Cell { key: h.finish(), level: Level::Mixed }
            }
        });
        let c = c.unwrap_or(Cell { key: 3, level: Level::Mixed });
        // With a density below 1, a black mask does not hide the layer completely.
        if c.level == Level::Empty && self.density < 1.0 { Cell { key: 1, level: Level::Mixed } } else { c }
    }

    pub fn is_white(&self) -> bool {
        self.density <= 0.0
    }
}

/// The smallest and largest finite value rule of the scene builder: a value that is not a
/// number becomes the default.
pub fn finite(v: f32, default: f32, low: f32, high: f32) -> f32 {
    if v.is_finite() { mx(low, mn(high, v)) } else { default }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Mask8;

    const ALL: Rect = Rect { x0: -500, y0: -500, x1: 1000, y1: 1000 };

    #[test]
    fn cells_know_empty_and_full_tiles() {
        let mut s = Surface::new(300, 200, Rgba8::new(1, 2, 3, 255));
        let p = PixelSource::new(Pixels::U8(&s.data), 300, 200, 0, 0, false, ALL);
        assert_eq!(p.cell(0, 0).level, Level::Full);
        assert_eq!(p.cell(1, 0).key, p.cell(0, 0).key, "equal content has an equal key");
        assert_eq!(p.cell(2, 0).level, Level::Mixed, "the layer ends in this tile");
        assert_eq!(p.cell(5, 5).level, Level::Empty);
        assert_eq!(p.cell(-1, 0).level, Level::Empty);
        assert_eq!(p.bounds(), Rect::new(0, 0, 300, 200));
        let old = p.cell(0, 0).key;
        let old_alpha = p.alpha_key(0, 0);
        s.set_pixel(5, 5, Rgba8::new(9, 2, 3, 255));
        let p = PixelSource::new(Pixels::U8(&s.data), 300, 200, 0, 0, false, ALL);
        assert_ne!(p.cell(0, 0).key, old);
        assert_eq!(p.alpha_key(0, 0), old_alpha, "a color edit keeps the alpha key");
    }

    #[test]
    fn invisible_colors_do_not_change_the_key() {
        let s = Surface::new(128, 128, Rgba8::new(200, 0, 0, 0));
        let p = PixelSource::new(Pixels::U8(&s.data), 128, 128, 0, 0, false, ALL);
        assert_eq!(p.cell(0, 0).level, Level::Empty);
        assert_eq!(p.cell(0, 0).key, EMPTY_CELL.key);
        assert_eq!(p.bounds(), Rect::EMPTY);
    }

    #[test]
    fn bounds_are_tight() {
        let mut s = Surface::blank(50, 40);
        s.set_pixel(7, 9, Rgba8::new(0, 0, 0, 1));
        s.set_pixel(31, 22, Rgba8::new(0, 0, 0, 255));
        s.set_pixel(3, 15, Rgba8::new(0, 0, 0, 255));
        let p = PixelSource::new(Pixels::U8(&s.data), 50, 40, 100, -20, false, ALL);
        assert_eq!(p.bounds(), Rect::new(103, -11, 132, 3));
    }

    #[test]
    fn a_wrong_buffer_size_and_a_far_position_are_empty() {
        let s = Surface::new(4, 4, Rgba8::white());
        assert!(PixelSource::new(Pixels::U8(&s.data), 40, 40, 0, 0, false, ALL).rect.is_empty());
        assert!(PixelSource::new(Pixels::U8(&s.data), 4, 4, i32::MIN, 0, false, ALL).rect.is_empty());
        assert!(PixelSource::new(Pixels::U8(&s.data), 4, 4, 0, i32::MAX, false, ALL).rect.is_empty());
        let p = PixelSource::new(Pixels::U8(&s.data), 40, 40, 0, 0, false, ALL);
        let (mut r, mut g, mut b, mut a) = ([1.0; 5], [1.0; 5], [1.0; 5], [1.0; 5]);
        p.load(0, 0, &mut r, &mut g, &mut b, &mut a);
        assert_eq!(a, [0.0; 5]);
    }

    #[test]
    fn float_pixels_become_valid_numbers() {
        let d = [f32::NAN, -1.0, 2.5, 0.5, f32::INFINITY, 1.0, 0.25, f32::NAN];
        for (linear, top) in [(true, 2.5), (false, 1.0)] {
            let p = PixelSource::new(Pixels::F32(&d), 2, 1, 0, 0, linear, ALL);
            let (mut r, mut g, mut b, mut a) = ([9.0; 2], [9.0; 2], [9.0; 2], [9.0; 2]);
            p.load(0, 0, &mut r, &mut g, &mut b, &mut a);
            assert_eq!((r[0], g[0], b[0], a[0]), (0.0, 0.0, top, 0.5));
            assert_eq!(a[1], 0.0);
            assert!(r[1].is_finite());
        }
    }

    #[test]
    fn masks_continue_outside_the_document() {
        let mut m = Mask8::new(10, 10, 255);
        m.set(0, 0, 51);
        let s = MaskSource::new(MaskData::U8(&m.data), 10, 10, (10, 10), 1.0, ALL);
        let mut a = [1.0; 4];
        s.mul(-5, -3, &mut a);
        assert!(a.iter().all(|v| (v - 0.2).abs() < 1e-6), "{a:?}");
        let mut a = [1.0; 2];
        s.mul(4, 15, &mut a);
        assert_eq!(a, [1.0; 2]);
        // A mask that is smaller than the document hides the rest.
        let s = MaskSource::new(MaskData::U8(&m.data), 10, 10, (20, 20), 0.75, ALL);
        let mut a = [1.0; 3];
        s.mul(4, 9, &mut a);
        assert_eq!(a, [1.0, 0.25, 0.25]);
    }
}
