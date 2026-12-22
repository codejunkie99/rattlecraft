//! Dense tensors of 32-bit floating point values.
//!
//! A tensor has four dimensions: batch (n), channels (c), height (h) and width (w). Weight
//! files and most papers use the memory order n, c, h, w. This runtime stores the order
//! n, h, c, w: all channels of one image row are next to each other. Then a convolution reads a
//! small contiguous part of the memory for one output row, safe code can divide the rows
//! between threads, and the compiler can use vector instructions along the width.

use std::fmt;

/// The largest number of values in one tensor (16 GiB of memory). The memory budget of a run
/// is normally much smaller. This limit only keeps the size arithmetic safe.
pub const MAX_VALUES: usize = if usize::BITS > 32 { (1u64 << 32) as usize } else { 1 << 28 };

/// Batch, channels, height and width.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub n: usize,
    pub c: usize,
    pub h: usize,
    pub w: usize,
}

impl Shape {
    pub const fn new(n: usize, c: usize, h: usize, w: usize) -> Self {
        Self { n, c, h, w }
    }

    /// The number of values. A shape with too many values gives an error.
    pub fn count(&self) -> Result<usize, String> {
        [self.c, self.h, self.w]
            .iter()
            .try_fold(self.n, |a, &b| a.checked_mul(b))
            .filter(|&v| v <= MAX_VALUES)
            .ok_or_else(|| format!("The tensor {self} is too large"))
    }

    pub fn bytes(&self) -> Result<usize, String> {
        Ok(self.count()? * 4)
    }

    pub fn dims(&self) -> [usize; 4] {
        [self.n, self.c, self.h, self.w]
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}x{}x{}x{}", self.n, self.c, self.h, self.w)
    }
}

impl fmt::Debug for Shape {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    shape: Shape,
    data: Vec<f32>,
}

impl Tensor {
    pub fn zeros(shape: Shape) -> Result<Self, String> {
        Self::filled(shape, 0.0)
    }

    pub fn filled(shape: Shape, value: f32) -> Result<Self, String> {
        let count = shape.count()?;
        if value == 0.0 {
            // The allocator gives zero pages, so a large tensor costs nothing before the first use.
            return Ok(Self { shape, data: vec![0.0; count] });
        }
        Ok(Self { shape, data: vec![value; count] })
    }

    /// Makes a tensor from values in the order n, h, c, w.
    pub fn from_rows(shape: Shape, data: Vec<f32>) -> Result<Self, String> {
        if data.len() != shape.count()? {
            return Err(format!("{} values do not fill the tensor {shape}", data.len()));
        }
        Ok(Self { shape, data })
    }

    /// Makes a tensor from values in the order n, c, h, w.
    pub fn from_nchw(shape: Shape, values: &[f32]) -> Result<Self, String> {
        if values.len() != shape.count()? {
            return Err(format!("{} values do not fill the tensor {shape}", values.len()));
        }
        let mut out = Self::zeros(shape)?;
        if values.is_empty() {
            return Ok(out);
        }
        for (i, row) in values.chunks_exact(shape.w).enumerate() {
            let (plane, y) = (i / shape.h, i % shape.h);
            out.row_mut(plane / shape.c, plane % shape.c, y).copy_from_slice(row);
        }
        Ok(out)
    }

    /// The values in the order n, c, h, w.
    pub fn to_nchw(&self) -> Vec<f32> {
        let s = self.shape;
        let mut out = Vec::with_capacity(self.data.len());
        for n in 0..s.n {
            for c in 0..s.c {
                for y in 0..s.h {
                    out.extend_from_slice(self.row(n, c, y));
                }
            }
        }
        out
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    /// All values in the order n, h, c, w.
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [f32] {
        &mut self.data
    }

    pub fn into_data(self) -> Vec<f32> {
        self.data
    }

    fn row_start(&self, n: usize, c: usize, y: usize) -> usize {
        ((n * self.shape.h + y) * self.shape.c + c) * self.shape.w
    }

    /// One image row of one channel.
    pub fn row(&self, n: usize, c: usize, y: usize) -> &[f32] {
        let i = self.row_start(n, c, y);
        &self.data[i..i + self.shape.w]
    }

    pub fn row_mut(&mut self, n: usize, c: usize, y: usize) -> &mut [f32] {
        let i = self.row_start(n, c, y);
        &mut self.data[i..i + self.shape.w]
    }

    pub fn at(&self, n: usize, c: usize, y: usize, x: usize) -> f32 {
        self.row(n, c, y)[x]
    }

    /// The number of values in one image row with all channels.
    pub fn line_len(&self) -> usize {
        self.shape.c * self.shape.w
    }

    /// Copies a rectangle of all channels.
    pub fn crop(&self, y0: usize, x0: usize, h: usize, w: usize) -> Result<Self, String> {
        let s = self.shape;
        if y0.checked_add(h).is_none_or(|v| v > s.h) || x0.checked_add(w).is_none_or(|v| v > s.w) {
            return Err(format!("The rectangle {w}x{h} at {x0},{y0} is outside the tensor {s}"));
        }
        let shape = Shape { h, w, ..s };
        let mut data = Vec::with_capacity(shape.count()?);
        for n in 0..s.n {
            for y in y0..y0 + h {
                for c in 0..s.c {
                    data.extend_from_slice(&self.row(n, c, y)[x0..x0 + w]);
                }
            }
        }
        Ok(Self { shape, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_order_keeps_the_channels_of_one_row_together() {
        let s = Shape::new(2, 3, 2, 2);
        let values: Vec<f32> = (0..24).map(|v| v as f32).collect();
        let t = Tensor::from_nchw(s, &values).unwrap();
        // Batch 0, row 0: channel 0, channel 1, channel 2.
        assert_eq!(&t.data()[..6], &[0.0, 1.0, 4.0, 5.0, 8.0, 9.0]);
        assert_eq!(t.at(1, 2, 1, 0), 22.0);
        assert_eq!(t.to_nchw(), values);
        assert_eq!(t.line_len(), 6);
    }

    #[test]
    fn a_crop_copies_all_channels_and_checks_the_limits() {
        let s = Shape::new(1, 2, 3, 4);
        let t = Tensor::from_nchw(s, &(0..24).map(|v| v as f32).collect::<Vec<_>>()).unwrap();
        let c = t.crop(1, 2, 2, 2).unwrap();
        assert_eq!(c.to_nchw(), vec![6.0, 7.0, 10.0, 11.0, 18.0, 19.0, 22.0, 23.0]);
        assert!(t.crop(2, 0, 2, 1).is_err());
        assert!(t.crop(usize::MAX, 0, 2, 1).is_err());
        assert!(t.crop(0, 3, 1, 2).is_err());
    }

    #[test]
    fn sizes_are_checked_before_memory_is_used() {
        assert!(Shape::new(1, usize::MAX, 2, 2).count().is_err());
        assert!(Shape::new(1, 1 << 20, 1 << 20, 1).count().is_err());
        assert!(Tensor::zeros(Shape::new(1, 65_536, 65_536, 2)).is_err());
        assert!(Tensor::from_nchw(Shape::new(1, 1, 2, 2), &[0.0; 3]).is_err());
        assert!(Tensor::from_rows(Shape::new(1, 1, 2, 2), vec![0.0; 5]).is_err());
        let empty = Tensor::from_nchw(Shape::new(1, 0, 2, 2), &[]).unwrap();
        assert!(empty.to_nchw().is_empty());
    }
}
