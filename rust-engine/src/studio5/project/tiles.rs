//! Immutable pixel buffers that many history states share.
//!
//! A [`Plane`] is a copy of one pixel buffer, divided into tiles. A new copy compares each tile
//! with the previous copy, and it reuses the tile when the bytes are equal. So a brush stroke
//! costs only the tiles that it touched, and an unchanged layer costs nothing.
//!
//! Tiles are blocks of rows and columns, not runs of memory. A vertical stroke through a wide
//! image then touches a few tiles instead of the complete buffer.

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use rayon::prelude::*;

/// Values in one tile row. This is 64 RGBA pixels or 256 mask pixels.
const SPAN: usize = 256;
/// Rows in one tile.
const ROWS: usize = 64;
/// Values in a complete tile.
const TILE: usize = SPAN * ROWS;
/// Buffers with fewer bands than this do not use the thread pool.
const PARALLEL_BANDS: usize = 4;

/// Counts the bytes of all live tiles of one history. Each tile subtracts its size when the
/// last owner drops it, so the count is exact at all times.
#[derive(Clone, Debug, Default)]
pub struct MemoryMeter(Arc<AtomicUsize>);

impl MemoryMeter {
    pub fn bytes(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

/// The value type of a buffer: `u8` for pixels and masks, `f32` for high dynamic range data.
pub trait Element: Copy + Default + Send + Sync + 'static {
    /// Compares the exact bits, so a NaN is equal to itself.
    fn same(a: &[Self], b: &[Self]) -> bool;
    fn is_zero(a: &[Self]) -> bool;
    /// One complete tile of zeros for all buffers. Most layers have large transparent areas.
    fn zero_tile() -> Arc<Tile<Self>>;
}

impl Element for u8 {
    fn same(a: &[u8], b: &[u8]) -> bool {
        a == b
    }

    fn is_zero(a: &[u8]) -> bool {
        a.iter().all(|&v| v == 0)
    }

    fn zero_tile() -> Arc<Tile<u8>> {
        static ZERO: LazyLock<Arc<Tile<u8>>> = LazyLock::new(|| Arc::new(Tile { data: vec![0; TILE], meter: None }));
        ZERO.clone()
    }
}

impl Element for f32 {
    fn same(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
    }

    fn is_zero(a: &[f32]) -> bool {
        a.iter().all(|v| v.to_bits() == 0)
    }

    fn zero_tile() -> Arc<Tile<f32>> {
        static ZERO: LazyLock<Arc<Tile<f32>>> = LazyLock::new(|| Arc::new(Tile { data: vec![0.0; TILE], meter: None }));
        ZERO.clone()
    }
}

/// The values of one tile, row after row. The zero tile can be longer than the tile that uses it.
pub struct Tile<T: Element> {
    data: Vec<T>,
    meter: Option<MemoryMeter>,
}

impl<T: Element> Drop for Tile<T> {
    fn drop(&mut self) {
        if let Some(m) = &self.meter {
            m.0.fetch_sub(self.data.len() * size_of::<T>(), Ordering::Relaxed);
        }
    }
}

/// The layout of the tiles in a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    /// Values in one buffer row.
    row: usize,
    /// Values in the complete buffer. The last row can be incomplete.
    len: usize,
}

impl Shape {
    /// A row length of zero, or a row that is longer than the buffer, still gives a valid
    /// layout. The session fields are public, so a caller can store a buffer of any length.
    fn new(row: usize, len: usize) -> Self {
        Self { row: if row == 0 || row > len { len.max(1) } else { row }, len }
    }

    fn columns(self) -> usize {
        self.row.div_ceil(SPAN)
    }

    fn bands(self) -> usize {
        self.len.div_ceil(self.row).div_ceil(ROWS)
    }

    /// The ranges of tile (`band`, `column`) in the buffer, one range for each row.
    fn segments(self, band: usize, column: usize) -> impl Iterator<Item = Range<usize>> {
        let left = column * SPAN;
        let right = (left + SPAN).min(self.row);
        let rows = self.len.div_ceil(self.row);
        (band * ROWS..((band + 1) * ROWS).min(rows)).filter_map(move |y| {
            let start = y * self.row + left;
            let end = (y * self.row + right).min(self.len);
            (start < end).then_some(start..end)
        })
    }
}

/// An immutable copy of one pixel buffer.
pub struct Plane<T: Element> {
    shape: Shape,
    /// Tiles in band order, then column order.
    tiles: Vec<Arc<Tile<T>>>,
}

fn tile_equals<T: Element>(tile: &Tile<T>, data: &[T], segments: impl Iterator<Item = Range<usize>>) -> bool {
    let mut at = 0;
    for s in segments {
        let n = s.len();
        if !T::same(&tile.data[at..at + n], &data[s]) {
            return false;
        }
        at += n;
    }
    true
}

impl<T: Element> Plane<T> {
    /// Copies `data`. `row` is the number of values in one image row. Tiles that are equal to
    /// the tiles of `previous` are shared. When all tiles are equal, the function returns
    /// `previous` itself, so two equal copies have the same address.
    pub fn capture(data: &[T], row: usize, previous: Option<&Arc<Plane<T>>>, meter: &MemoryMeter) -> Arc<Plane<T>> {
        let shape = Shape::new(row, data.len());
        let old = previous.filter(|p| p.shape == shape);
        let columns = shape.columns();
        let band = |b: usize| -> Vec<Option<Arc<Tile<T>>>> {
            let mut out: Vec<Option<Arc<Tile<T>>>> = Vec::with_capacity(columns);
            for c in 0..columns {
                let kept = old.map(|p| &p.tiles[b * columns + c]);
                if kept.is_some_and(|t| tile_equals(t, data, shape.segments(b, c))) {
                    out.push(None);
                    continue;
                }
                let tile = if shape.segments(b, c).all(|s| T::is_zero(&data[s])) {
                    T::zero_tile()
                } else {
                    // Flat areas repeat the tile on the left.
                    let left = c.checked_sub(1).and_then(|l| out[l].clone().or_else(|| old.map(|p| p.tiles[b * columns + l].clone())));
                    let same_width = (c + 1) * SPAN <= shape.row;
                    match left {
                        Some(t) if same_width && tile_equals(&t, data, shape.segments(b, c)) => t,
                        _ => {
                            let mut values = Vec::with_capacity(TILE.min(data.len()));
                            for s in shape.segments(b, c) {
                                values.extend_from_slice(&data[s]);
                            }
                            meter.0.fetch_add(values.len() * size_of::<T>(), Ordering::Relaxed);
                            Arc::new(Tile { data: values, meter: Some(meter.clone()) })
                        }
                    }
                };
                out.push(Some(tile));
            }
            out
        };
        let bands: Vec<Vec<Option<Arc<Tile<T>>>>> = if shape.bands() < PARALLEL_BANDS {
            (0..shape.bands()).map(band).collect()
        } else {
            (0..shape.bands()).into_par_iter().map(band).collect()
        };
        if let Some(p) = old
            && bands.iter().flatten().all(Option::is_none)
        {
            return p.clone();
        }
        let tiles = bands
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, t)| match (t, old) {
                (Some(t), _) => t,
                (None, Some(p)) => p.tiles[i].clone(),
                (None, None) => T::zero_tile(),
            })
            .collect();
        Arc::new(Plane { shape, tiles })
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.shape.len
    }

    /// Compares the copy with a buffer.
    pub fn equals(&self, data: &[T]) -> bool {
        if data.len() != self.shape.len {
            return false;
        }
        let columns = self.shape.columns();
        let band = |b: usize| (0..columns).all(|c| tile_equals(&self.tiles[b * columns + c], data, self.shape.segments(b, c)));
        if self.shape.bands() < PARALLEL_BANDS {
            (0..self.shape.bands()).all(band)
        } else {
            (0..self.shape.bands()).into_par_iter().all(band)
        }
    }

    pub fn to_vec(&self) -> Vec<T> {
        let mut out = vec![T::default(); self.shape.len];
        let zero = T::zero_tile();
        self.write(&mut out, |i| !Arc::ptr_eq(&self.tiles[i], &zero));
        out
    }

    /// Makes `out` equal to this copy. `live` is an exact copy of the current content of `out`,
    /// if the caller has one. Then the function reads and writes only the tiles that differ.
    pub fn restore(&self, out: &mut Vec<T>, live: Option<&Plane<T>>) {
        if out.len() != self.shape.len {
            *out = self.to_vec();
            return;
        }
        match live.filter(|p| p.shape == self.shape) {
            Some(p) => self.write(out, |i| !Arc::ptr_eq(&self.tiles[i], &p.tiles[i])),
            None => self.write(out, |_| true),
        }
    }

    /// Writes the tiles for which `select(index)` is true. Rows that are already equal are not
    /// written, because most callers restore a buffer that has few changes.
    fn write(&self, out: &mut [T], select: impl Fn(usize) -> bool + Sync) {
        let shape = self.shape;
        let columns = shape.columns();
        let band = |(b, rows): (usize, &mut [T])| {
            let first = b * ROWS * shape.row;
            for c in 0..columns {
                let i = b * columns + c;
                if !select(i) {
                    continue;
                }
                let mut at = 0;
                for s in shape.segments(b, c) {
                    let source = &self.tiles[i].data[at..at + s.len()];
                    let target = &mut rows[s.start - first..s.end - first];
                    if !T::same(target, source) {
                        target.copy_from_slice(source);
                    }
                    at += s.len();
                }
            }
        };
        let band_len = shape.row * ROWS;
        if shape.bands() < PARALLEL_BANDS {
            out.chunks_mut(band_len).enumerate().for_each(band);
        } else {
            out.par_chunks_mut(band_len).enumerate().for_each(band);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(len: usize, seed: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 31 + seed * 17) ^ (i >> 7)) as u8).collect()
    }

    #[test]
    fn a_copy_keeps_every_shape_exactly() {
        let meter = MemoryMeter::default();
        for (row, len) in [(0, 0), (0, 5), (1, 1), (4, 4), (4, 7), (256, 256 * 64), (300, 300 * 65), (7680, 7680 * 130), (1000, 999), (1028, 1028 * 63 + 5)] {
            let data = pattern(len, row);
            let p = Plane::capture(&data, row, None, &meter);
            assert_eq!(p.len(), len);
            assert_eq!(p.to_vec(), data, "row {row} len {len}");
            assert!(p.equals(&data));
            if len > 0 {
                let mut other = data.clone();
                other[len - 1] ^= 1;
                assert!(!p.equals(&other), "row {row} len {len}");
                let mut target = other.clone();
                p.restore(&mut target, None);
                assert_eq!(target, data);
                let live = Plane::capture(&other, row, Some(&p), &meter);
                p.restore(&mut other, Some(&live));
                assert_eq!(other, data);
            }
        }
        assert_eq!(meter.bytes(), 0, "each tile returns its memory");
    }

    #[test]
    fn equal_tiles_are_shared_and_the_meter_is_exact() {
        let meter = MemoryMeter::default();
        let row = 1024;
        let mut data = pattern(row * 256, 3);
        let a = Plane::capture(&data, row, None, &meter);
        assert_eq!(meter.bytes(), data.len());
        let same = Plane::capture(&data, row, Some(&a), &meter);
        assert!(Arc::ptr_eq(&a, &same), "an equal buffer gives the same copy");
        // One changed value costs one tile.
        data[row * 100 + 300] ^= 0xff;
        let b = Plane::capture(&data, row, Some(&a), &meter);
        assert_eq!(meter.bytes(), row * 256 + TILE);
        assert_eq!(b.to_vec(), data);
        drop((a, same));
        assert_eq!(meter.bytes(), row * 256);
        drop(b);
        assert_eq!(meter.bytes(), 0);
    }

    #[test]
    fn flat_areas_cost_little_memory() {
        let meter = MemoryMeter::default();
        let row = 1920 * 4;
        let blank = Plane::capture(&vec![0u8; row * 1080], row, None, &meter);
        assert_eq!(meter.bytes(), 0);
        let white = Plane::capture(&vec![255u8; row * 1080], row, None, &meter);
        assert_eq!(meter.bytes(), 1080 * SPAN, "one tile for each band");
        assert!(white.to_vec().iter().all(|&v| v == 255));
        assert!(blank.to_vec().iter().all(|&v| v == 0));
        // A narrow last column does not reuse the tile on the left, because its rows are shorter.
        let odd = vec![7u8; 300 * 70];
        assert_eq!(Plane::capture(&odd, 300, None, &meter).to_vec(), odd);
    }

    #[test]
    fn a_plane_of_floats_compares_bits() {
        let meter = MemoryMeter::default();
        let data = vec![f32::NAN, -0.0, 0.0, 1.5e30];
        let a = Plane::capture(&data, 4, None, &meter);
        assert!(Arc::ptr_eq(&a, &Plane::capture(&data, 4, Some(&a), &meter)));
        assert!(!a.equals(&[f32::NAN, 0.0, 0.0, 1.5e30]), "-0.0 is not 0.0");
        let back = a.to_vec();
        assert!(back.iter().zip(&data).all(|(x, y)| x.to_bits() == y.to_bits()));
    }
}
