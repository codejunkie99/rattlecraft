//! Padding modes, and the padded copy that a convolution reads.

use std::borrow::Cow;

use super::parallel::for_lines;
use super::tensor::{Shape, Tensor};

/// The values outside the image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PadMode {
    #[default]
    Zeros,
    /// Mirrors the image without a second copy of the edge pixel.
    Reflect,
    /// Repeats the edge pixel.
    Replicate,
    /// Continues at the opposite edge.
    Circular,
}

impl PadMode {
    pub const NAMES: &'static [&'static str] = &["zeros", "reflect", "replicate", "circular"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "zeros" => Some(Self::Zeros),
            "reflect" => Some(Self::Reflect),
            "replicate" => Some(Self::Replicate),
            "circular" => Some(Self::Circular),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Zeros => "zeros",
            Self::Reflect => "reflect",
            Self::Replicate => "replicate",
            Self::Circular => "circular",
        }
    }

    /// The largest padding on one side that this mode permits for `size` pixels.
    fn limit(self, size: usize) -> usize {
        match self {
            Self::Zeros | Self::Replicate => usize::MAX,
            Self::Reflect => size.saturating_sub(1),
            Self::Circular => size,
        }
    }

    /// The source position of the padded position `i - before`. `None` means zero.
    fn source(self, i: usize, before: usize, size: usize) -> Option<usize> {
        if i >= before && i - before < size {
            return Some(i - before);
        }
        let (p, n) = (i as i64 - before as i64, size as i64);
        match self {
            Self::Zeros => None,
            Self::Replicate => Some(p.clamp(0, n - 1) as usize),
            Self::Circular => Some(p.rem_euclid(n) as usize),
            Self::Reflect => Some(if p < 0 { -p } else { 2 * (n - 1) - p } as usize),
        }
    }
}

/// Padding in the order top, left, bottom, right.
pub type Padding = [usize; 4];

/// The shape after padding, or an error if the mode does not permit this padding.
pub fn padded_shape(input: Shape, padding: Padding, mode: PadMode) -> Result<Shape, String> {
    let [top, left, bottom, right] = padding;
    let vertical = mode.limit(input.h);
    let horizontal = mode.limit(input.w);
    if top > vertical || bottom > vertical || left > horizontal || right > horizontal {
        return Err(format!("The {} padding {padding:?} is too large for the tensor {input}", mode.name()));
    }
    let grow = |size: usize, a: usize, b: usize| size.checked_add(a)?.checked_add(b);
    let too_large = || format!("The padding {padding:?} is too large");
    let shape = Shape {
        h: grow(input.h, top, bottom).ok_or_else(too_large)?,
        w: grow(input.w, left, right).ok_or_else(too_large)?,
        ..input
    };
    shape.count()?;
    Ok(shape)
}

/// Adds pixels around the image.
pub fn pad(input: &Tensor, padding: Padding, mode: PadMode) -> Result<Tensor, String> {
    let shape = padded_shape(input.shape(), padding, mode)?;
    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    for_lines(out.data_mut(), line, line, |i, dst| {
        copy_padded_line(input, padding, mode, shape, i, dst);
    });
    Ok(out)
}

fn copy_padded_line(input: &Tensor, padding: Padding, mode: PadMode, shape: Shape, line: usize, dst: &mut [f32]) {
    let s = input.shape();
    let left = padding[1];
    let (n, y) = (line / shape.h, line % shape.h);
    let Some(sy) = mode.source(y, padding[0], s.h) else {
        dst.fill(0.0);
        return;
    };
    for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
        let src = input.row(n, c, sy);
        row[left..left + s.w].copy_from_slice(src);
        for x in (0..left).chain(left + s.w..shape.w) {
            row[x] = mode.source(x, left, s.w).map_or(0.0, |sx| src[sx]);
        }
    }
}

/// The input rows of a convolution: padded, and split for the horizontal stride.
///
/// For the stride s, each row is stored as s parts. Part p has the columns p, p + s, p + 2s, ...
/// Then the convolution reads neighbour values for neighbour outputs with each stride.
pub struct SourceRows<'a> {
    pub data: Cow<'a, [f32]>,
    /// The number of padded rows in one batch entry.
    pub rows: usize,
    pub row_len: usize,
    pub part_len: usize,
}

impl<'a> SourceRows<'a> {
    pub fn new(input: &'a Tensor, padding: Padding, mode: PadMode, stride: usize) -> Result<Self, String> {
        let s = input.shape();
        if stride == 1 && padding == [0; 4] {
            return Ok(Self { data: Cow::Borrowed(input.data()), rows: s.h, row_len: s.w, part_len: s.w });
        }
        let shape = padded_shape(s, padding, mode)?;
        if stride == 1 {
            let data = pad(input, padding, mode)?.into_data();
            return Ok(Self { data: Cow::Owned(data), rows: shape.h, row_len: shape.w, part_len: shape.w });
        }
        let part_len = shape.w.div_ceil(stride);
        let row_len = part_len * stride;
        let mut data = vec![0.0; Shape { w: row_len, ..shape }.count()?];
        let line = s.c * shape.w;
        for_lines(&mut data, s.c * row_len, line, |i, dst| {
            let mut padded = vec![0.0; line];
            copy_padded_line(input, padding, mode, shape, i, &mut padded);
            for (row, parts) in padded.chunks_exact(shape.w).zip(dst.chunks_exact_mut(row_len)) {
                for (p, part) in parts.chunks_exact_mut(part_len).enumerate() {
                    for (d, v) in part.iter_mut().zip(row.iter().skip(p).step_by(stride)) {
                        *d = *v;
                    }
                }
            }
        });
        Ok(Self { data: Cow::Owned(data), rows: shape.h, row_len, part_len })
    }

    /// The memory that [`SourceRows::new`] allocates.
    pub fn bytes(input: Shape, padding: Padding, stride: usize) -> Result<usize, String> {
        if stride == 1 && padding == [0; 4] {
            return Ok(0);
        }
        let shape = padded_shape(input, padding, PadMode::Zeros)?;
        Shape { w: shape.w.div_ceil(stride) * stride, ..shape }.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(values: &[f32]) -> Tensor {
        Tensor::from_nchw(Shape::new(1, 1, 1, values.len()), values).unwrap()
    }

    #[test]
    fn each_mode_gives_the_known_values() {
        let t = line(&[1.0, 2.0, 3.0, 4.0]);
        let run = |mode| pad(&t, [0, 3, 0, 2], mode).unwrap().to_nchw();
        assert_eq!(run(PadMode::Zeros), [0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 0.0, 0.0]);
        assert_eq!(run(PadMode::Reflect), [4.0, 3.0, 2.0, 1.0, 2.0, 3.0, 4.0, 3.0, 2.0]);
        assert_eq!(run(PadMode::Replicate), [1.0, 1.0, 1.0, 1.0, 2.0, 3.0, 4.0, 4.0, 4.0]);
        assert_eq!(run(PadMode::Circular), [2.0, 3.0, 4.0, 1.0, 2.0, 3.0, 4.0, 1.0, 2.0]);
        for name in PadMode::NAMES {
            assert_eq!(PadMode::from_name(name).unwrap().name(), *name);
        }
        assert_eq!(PadMode::from_name("mirror"), None);
    }

    #[test]
    fn vertical_padding_and_all_channels_are_correct() {
        let t = Tensor::from_nchw(Shape::new(1, 2, 2, 1), &[1.0, 2.0, 3.0, 4.0]).unwrap();
        let p = pad(&t, [1, 1, 2, 0], PadMode::Replicate).unwrap();
        assert_eq!(p.shape(), Shape::new(1, 2, 5, 2));
        assert_eq!(p.to_nchw(), [1., 1., 1., 1., 2., 2., 2., 2., 2., 2., 3., 3., 3., 3., 4., 4., 4., 4., 4., 4.]);
    }

    #[test]
    fn a_padding_that_a_mode_cannot_fill_gives_an_error() {
        let t = line(&[1.0, 2.0, 3.0]);
        assert!(pad(&t, [0, 3, 0, 0], PadMode::Reflect).is_err());
        assert!(pad(&t, [0, 2, 0, 2], PadMode::Reflect).is_ok());
        assert!(pad(&t, [0, 4, 0, 0], PadMode::Circular).is_err());
        assert!(pad(&t, [1, 0, 0, 0], PadMode::Reflect).is_err(), "one row has no mirror row");
        assert!(pad(&t, [0, usize::MAX, 0, 0], PadMode::Zeros).is_err());
    }

    #[test]
    fn rows_are_split_for_the_stride() {
        let t = line(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        let r = SourceRows::new(&t, [0, 1, 0, 0], PadMode::Zeros, 2).unwrap();
        assert_eq!((r.rows, r.row_len, r.part_len), (1, 6, 3));
        assert_eq!(&r.data[..], &[0.0, 2.0, 4.0, 1.0, 3.0, 5.0]);
        assert_eq!(SourceRows::bytes(t.shape(), [0, 1, 0, 0], 2).unwrap(), 24);
        assert!(matches!(SourceRows::new(&t, [0; 4], PadMode::Zeros, 1).unwrap().data, Cow::Borrowed(_)));
    }
}
