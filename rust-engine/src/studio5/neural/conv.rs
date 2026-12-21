//! Convolution and transposed convolution with any kernel, stride, dilation and group count.

use super::kernels::add_taps;
use super::padding::{PadMode, Padding, SourceRows, padded_shape};
use super::parallel::for_lines;
use super::tensor::{Shape, Tensor};

/// Wide rows are processed in blocks of this many columns. The input values of one block for a
/// 3x3 kernel with 32 channels then stay in the first-level cache.
const BLOCK: usize = 192;

/// The largest kernel size, stride and dilation. Real models use much smaller values.
pub const MAX_WINDOW: usize = 1024;

/// The parameters of a convolution. The weights have the order: output channel, input channel of
/// the group, kernel row, kernel column.
#[derive(Clone, Debug, PartialEq)]
pub struct ConvSpec {
    pub in_channels: usize,
    pub out_channels: usize,
    pub kernel: [usize; 2],
    pub stride: [usize; 2],
    pub dilation: [usize; 2],
    pub padding: Padding,
    pub mode: PadMode,
    pub groups: usize,
}

/// The number of pixels that a kernel with a dilation covers.
pub fn extent(kernel: usize, dilation: usize) -> usize {
    dilation * (kernel - 1) + 1
}

fn check_window(kernel: [usize; 2], stride: [usize; 2], dilation: [usize; 2]) -> Result<(), String> {
    for (name, v) in [("kernel", kernel), ("stride", stride), ("dilation", dilation)] {
        if v.iter().any(|&n| n == 0 || n > MAX_WINDOW) {
            return Err(format!("The {name} {v:?} must be between 1 and {MAX_WINDOW}"));
        }
    }
    Ok(())
}

fn check_groups(in_channels: usize, out_channels: usize, groups: usize) -> Result<(), String> {
    if groups == 0 || in_channels == 0 || out_channels == 0 || in_channels % groups != 0 || out_channels % groups != 0 {
        return Err(format!("{groups} groups do not divide {in_channels} input and {out_channels} output channels"));
    }
    Ok(())
}

fn check_channels(input: Shape, expected: usize) -> Result<(), String> {
    if input.c == expected {
        Ok(())
    } else {
        Err(format!("The layer needs {expected} input channels, but the input has {}", input.c))
    }
}

fn check_weights(weight: &[f32], expected: usize, bias: Option<&[f32]>, out_channels: usize) -> Result<(), String> {
    if weight.len() != expected {
        return Err(format!("The layer needs {expected} weights, but the tensor has {}", weight.len()));
    }
    match bias {
        Some(b) if b.len() != out_channels => {
            Err(format!("The layer needs {out_channels} bias values, but the tensor has {}", b.len()))
        }
        _ => Ok(()),
    }
}

impl ConvSpec {
    /// A convolution with stride 1 that keeps the image size.
    pub fn same(in_channels: usize, out_channels: usize, kernel: usize) -> Self {
        let (before, after) = ((kernel - 1) / 2, kernel / 2);
        Self {
            in_channels,
            out_channels,
            kernel: [kernel; 2],
            stride: [1; 2],
            dilation: [1; 2],
            padding: [before, before, after, after],
            mode: PadMode::Zeros,
            groups: 1,
        }
    }

    pub fn weight_count(&self) -> usize {
        self.out_channels * (self.in_channels / self.groups) * self.kernel[0] * self.kernel[1]
    }

    pub fn output_shape(&self, input: Shape) -> Result<Shape, String> {
        check_window(self.kernel, self.stride, self.dilation)?;
        check_groups(self.in_channels, self.out_channels, self.groups)?;
        check_channels(input, self.in_channels)?;
        let padded = padded_shape(input, self.padding, self.mode)?;
        let size = |total: usize, axis: usize| {
            let e = extent(self.kernel[axis], self.dilation[axis]);
            total.checked_sub(e).map(|rest| rest / self.stride[axis] + 1).ok_or_else(|| {
                format!("The {}x{} kernel is larger than the padded input {padded}", self.kernel[0], self.kernel[1])
            })
        };
        let out = Shape::new(input.n, self.out_channels, size(padded.h, 0)?, size(padded.w, 1)?);
        out.count()?;
        Ok(out)
    }

    /// The number of multiplications for one output pixel.
    pub fn cost_per_pixel(&self) -> usize {
        self.weight_count()
    }

    pub fn scratch_bytes(&self, input: Shape) -> Result<usize, String> {
        SourceRows::bytes(input, self.padding, self.stride[1])
    }
}

pub fn conv2d(input: &Tensor, weight: &[f32], bias: Option<&[f32]>, spec: &ConvSpec) -> Result<Tensor, String> {
    let shape = spec.output_shape(input.shape())?;
    check_weights(weight, spec.weight_count(), bias, spec.out_channels)?;
    let [kh, kw] = spec.kernel;
    let [sh, sw] = spec.stride;
    let [dh, dw] = spec.dilation;
    let (group_in, group_out) = (spec.in_channels / spec.groups, spec.out_channels / spec.groups);
    let src = SourceRows::new(input, spec.padding, spec.mode, sw)?;

    // The place of each weight relative to the first padded row of an output row.
    let taps = group_in * kh * kw;
    let mut offsets = Vec::with_capacity(taps);
    for i in 0..group_in {
        for ky in 0..kh {
            for column in (0..kw).map(|kx| kx * dw) {
                offsets.push((ky * dh * spec.in_channels + i) * src.row_len + (column % sw) * src.part_len + column / sw);
            }
        }
    }

    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    for_lines(out.data_mut(), line, line * taps, |i, dst| {
        let (n, y) = (i / shape.h, i % shape.h);
        let first = (n * src.rows + y * sh) * spec.in_channels * src.row_len;
        for x0 in (0..shape.w).step_by(BLOCK) {
            let x1 = (x0 + BLOCK).min(shape.w);
            for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
                let row = &mut row[x0..x1];
                row.fill(bias.map_or(0.0, |b| b[c]));
                let start = first + (c / group_out) * group_in * src.row_len + x0;
                add_taps(row, &src.data[start..], &offsets, &weight[c * taps..(c + 1) * taps]);
            }
        }
    });
    Ok(out)
}

/// The parameters of a transposed convolution. The weights have the order: input channel, output
/// channel of the group, kernel row, kernel column.
#[derive(Clone, Debug, PartialEq)]
pub struct ConvTransposeSpec {
    pub in_channels: usize,
    pub out_channels: usize,
    pub kernel: [usize; 2],
    pub stride: [usize; 2],
    pub dilation: [usize; 2],
    /// Pixels to remove from the result at the top, left, bottom and right.
    pub padding: Padding,
    /// Rows at the bottom and columns at the right to add to the result.
    pub output_padding: [usize; 2],
    pub groups: usize,
}

impl ConvTransposeSpec {
    pub fn weight_count(&self) -> usize {
        self.in_channels * (self.out_channels / self.groups) * self.kernel[0] * self.kernel[1]
    }

    pub fn output_shape(&self, input: Shape) -> Result<Shape, String> {
        check_window(self.kernel, self.stride, self.dilation)?;
        check_groups(self.in_channels, self.out_channels, self.groups)?;
        check_channels(input, self.in_channels)?;
        input.count()?;
        let size = |n: usize, axis: usize| {
            let extra = self.output_padding[axis];
            if extra >= self.stride[axis].max(self.dilation[axis]) {
                return Err(format!("The output padding {extra} must be smaller than the stride or the dilation"));
            }
            let total = (n - 1) * self.stride[axis] + extent(self.kernel[axis], self.dilation[axis]) + extra;
            self.padding[axis]
                .checked_add(self.padding[axis + 2])
                .and_then(|cut| total.checked_sub(cut))
                .filter(|&v| v > 0)
                .ok_or_else(|| format!("The padding {:?} removes the complete result", self.padding))
        };
        if input.h == 0 || input.w == 0 {
            return Err(format!("The tensor {input} is empty"));
        }
        let out = Shape::new(input.n, self.out_channels, size(input.h, 0)?, size(input.w, 1)?);
        out.count()?;
        Ok(out)
    }

    /// The approximate number of multiplications for one output pixel.
    pub fn cost_per_pixel(&self) -> usize {
        (self.weight_count() / (self.stride[0] * self.stride[1])).max(1)
    }

    /// Zero columns at the left and at the right that make all reads valid.
    fn margins(&self) -> (usize, usize) {
        let reach = self.dilation[1] * (self.kernel[1] - 1);
        (reach / self.stride[1], (reach + self.output_padding[1]) / self.stride[1] + 1)
    }

    pub fn scratch_bytes(&self, input: Shape) -> Result<usize, String> {
        let (left, right) = self.margins();
        SourceRows::bytes(input, [0, left, 0, right], 1)
    }
}

pub fn conv_transpose2d(
    input: &Tensor,
    weight: &[f32],
    bias: Option<&[f32]>,
    spec: &ConvTransposeSpec,
) -> Result<Tensor, String> {
    let s = input.shape();
    let shape = spec.output_shape(s)?;
    check_weights(weight, spec.weight_count(), bias, spec.out_channels)?;
    let [kh, kw] = spec.kernel;
    let [sh, sw] = spec.stride;
    let [dh, dw] = spec.dilation;
    let [top, left, ..] = spec.padding;
    let (group_in, group_out) = (spec.in_channels / spec.groups, spec.out_channels / spec.groups);
    let (margin_left, margin_right) = spec.margins();
    let src = SourceRows::new(input, [0, margin_left, 0, margin_right], PadMode::Zeros, 1)?;

    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    let work = line.saturating_mul(spec.cost_per_pixel());
    for_lines(out.data_mut(), line, work, |i, dst| {
        let (n, y) = (i / shape.h, i % shape.h);
        // Column `x` of the result is column `x + left` of the complete result. A kernel row or
        // column adds to this place only if the distance is a multiple of the stride.
        let rows: Vec<(usize, usize)> = (0..kh)
            .filter_map(|ky| {
                let d = (y + top).checked_sub(ky * dh)?;
                (d % sh == 0 && d / sh < s.h).then_some((ky, d / sh))
            })
            .collect();
        let mut part = vec![0.0; shape.w.div_ceil(sw)];
        let (mut offsets, mut weights) = (Vec::new(), Vec::new());
        for (c, dst_row) in dst.chunks_exact_mut(shape.w).enumerate() {
            let (group, c_in_group) = (c / group_out, c % group_out);
            for phase in 0..sw {
                // The first result column with `(x + left) % stride == phase`.
                let x0 = (phase + sw - left % sw) % sw;
                if x0 >= shape.w {
                    continue;
                }
                let count = (shape.w - x0).div_ceil(sw);
                let first = (x0 + left) / sw;
                offsets.clear();
                weights.clear();
                for ci in group * group_in..(group + 1) * group_in {
                    for &(ky, sy) in &rows {
                        for kx in (0..kw).filter(|kx| kx * dw % sw == phase) {
                            let row = ((n * s.h + sy) * spec.in_channels + ci) * src.row_len;
                            offsets.push(row + margin_left + first - kx * dw / sw);
                            weights.push(weight[((ci * group_out + c_in_group) * kh + ky) * kw + kx]);
                        }
                    }
                }
                let part = &mut part[..count];
                part.fill(bias.map_or(0.0, |b| b[c]));
                add_taps(part, &src.data, &offsets, &weights);
                for (d, v) in dst_row[x0..].iter_mut().step_by(sw).zip(part.iter()) {
                    *d = *v;
                }
            }
        }
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::reference::{self, Values, assert_close};
    use super::*;

    #[test]
    fn a_convolution_gives_the_known_values() {
        let input = Tensor::from_nchw(Shape::new(1, 1, 3, 3), &[1., 2., 3., 4., 5., 6., 7., 8., 9.]).unwrap();
        // A kernel that is not symmetric shows that the layer computes a correlation, as in all
        // frameworks, and does not mirror the kernel.
        let weight = [0., 1., 0., 0., 0., 2., 0., 0., 0.];
        let out = conv2d(&input, &weight, Some(&[0.5]), &ConvSpec::same(1, 1, 3)).unwrap();
        assert_eq!(out.to_nchw(), [4.5, 6.5, 0.5, 11.5, 14.5, 3.5, 20.5, 23.5, 6.5]);
        let valid = ConvSpec { padding: [0; 4], ..ConvSpec::same(1, 1, 3) };
        assert_eq!(conv2d(&input, &weight, None, &valid).unwrap().to_nchw(), [14.0]);
    }

    #[test]
    fn a_transposed_convolution_gives_the_known_values() {
        let input = Tensor::from_nchw(Shape::new(1, 1, 2, 2), &[1., 2., 3., 4.]).unwrap();
        let spec = ConvTransposeSpec {
            in_channels: 1,
            out_channels: 1,
            kernel: [2, 2],
            stride: [2, 2],
            dilation: [1, 1],
            padding: [0; 4],
            output_padding: [0; 2],
            groups: 1,
        };
        let out = conv_transpose2d(&input, &[1., 10., 100., 1000.], None, &spec).unwrap();
        let expected = [1., 10., 2., 20., 100., 1000., 200., 2000., 3., 30., 4., 40., 300., 3000., 400., 4000.];
        assert_eq!(out.to_nchw(), expected);
        let overlap = ConvTransposeSpec { stride: [1, 1], ..spec };
        let out = conv_transpose2d(&input, &[1., 1., 1., 1.], Some(&[0.5]), &overlap).unwrap();
        assert_eq!(out.to_nchw(), [1.5, 3.5, 2.5, 4.5, 10.5, 6.5, 3.5, 7.5, 4.5]);
    }

    #[test]
    fn random_convolutions_equal_the_reference() {
        let mut r = Values(1);
        let mut tested = 0;
        while tested < 300 {
            let groups = [1, 1, 1, 2, 3][r.range(0, 4)];
            let spec = ConvSpec {
                in_channels: groups * r.range(1, 3),
                out_channels: groups * r.range(1, 4),
                kernel: [r.range(1, 5), r.range(1, 5)],
                stride: [r.range(1, 3), r.range(1, 3)],
                dilation: [r.range(1, 3), r.range(1, 3)],
                padding: [r.range(0, 3), r.range(0, 3), r.range(0, 3), r.range(0, 3)],
                mode: [PadMode::Zeros, PadMode::Reflect, PadMode::Replicate, PadMode::Circular][r.range(0, 3)],
                groups,
            };
            let size = Shape::new(r.range(1, 2), spec.in_channels, r.range(1, 12), r.range(1, 12));
            let input = r.tensor(size);
            let Ok(shape) = spec.output_shape(input.shape()) else { continue };
            let weight = r.list(spec.weight_count());
            let bias = r.list(spec.out_channels);
            let bias = (r.range(0, 1) == 1).then_some(&bias[..]);
            let out = conv2d(&input, &weight, bias, &spec).unwrap();
            assert_close(&out, &reference::conv2d(&input, &weight, bias, &spec, shape), 1e-5, &format!("{spec:?}"));
            tested += 1;
        }
    }

    #[test]
    fn random_transposed_convolutions_equal_the_reference() {
        let mut r = Values(2);
        let mut tested = 0;
        while tested < 300 {
            let groups = [1, 1, 1, 2, 3][r.range(0, 4)];
            let spec = ConvTransposeSpec {
                in_channels: groups * r.range(1, 3),
                out_channels: groups * r.range(1, 4),
                kernel: [r.range(1, 5), r.range(1, 5)],
                stride: [r.range(1, 4), r.range(1, 4)],
                dilation: [r.range(1, 3), r.range(1, 3)],
                padding: [r.range(0, 3), r.range(0, 3), r.range(0, 3), r.range(0, 3)],
                output_padding: [r.range(0, 2), r.range(0, 2)],
                groups,
            };
            let size = Shape::new(r.range(1, 2), spec.in_channels, r.range(1, 8), r.range(1, 8));
            let input = r.tensor(size);
            let Ok(shape) = spec.output_shape(input.shape()) else { continue };
            let weight = r.list(spec.weight_count());
            let bias = r.list(spec.out_channels);
            let bias = (r.range(0, 1) == 1).then_some(&bias[..]);
            let out = conv_transpose2d(&input, &weight, bias, &spec).unwrap();
            let expected = reference::conv_transpose2d(&input, &weight, bias, &spec, shape);
            assert_close(&out, &expected, 1e-5, &format!("{spec:?}"));
            tested += 1;
        }
    }

    #[test]
    fn wide_depthwise_and_pointwise_layers_equal_the_reference() {
        let mut r = Values(3);
        let input = r.tensor(Shape::new(1, 6, 5, 2 * BLOCK + 37));
        let depthwise = ConvSpec { groups: 6, ..ConvSpec::same(6, 6, 3) };
        let pointwise = ConvSpec::same(6, 11, 1);
        let strided = ConvSpec { stride: [2, 2], ..ConvSpec::same(6, 4, 3) };
        for spec in [depthwise, pointwise, strided] {
            let weight = r.list(spec.weight_count());
            let shape = spec.output_shape(input.shape()).unwrap();
            let out = conv2d(&input, &weight, None, &spec).unwrap();
            assert_close(&out, &reference::conv2d(&input, &weight, None, &spec, shape), 1e-5, &format!("{spec:?}"));
        }
    }

    #[test]
    fn invalid_layers_give_errors() {
        let input = Tensor::zeros(Shape::new(1, 4, 5, 5)).unwrap();
        let ok = ConvSpec::same(4, 2, 3);
        let w = vec![0.0; ok.weight_count()];
        assert!(conv2d(&input, &w, None, &ok).is_ok());
        assert!(conv2d(&input, &w[1..], None, &ok).is_err());
        assert!(conv2d(&input, &w, Some(&[0.0; 3]), &ok).is_err());
        let bad = [
            ConvSpec { in_channels: 3, ..ok.clone() },
            ConvSpec { groups: 0, ..ok.clone() },
            ConvSpec { groups: 3, ..ok.clone() },
            ConvSpec { kernel: [0, 3], ..ok.clone() },
            ConvSpec { stride: [0, 1], ..ok.clone() },
            ConvSpec { dilation: [1, usize::MAX], ..ok.clone() },
            ConvSpec { kernel: [9, 9], ..ok.clone() },
            ConvSpec { padding: [usize::MAX, 0, 1, 0], ..ok.clone() },
            ConvSpec { padding: [5, 0, 0, 0], mode: PadMode::Reflect, ..ok.clone() },
        ];
        for spec in bad {
            assert!(spec.output_shape(input.shape()).is_err(), "{spec:?}");
        }
        let t = ConvTransposeSpec {
            in_channels: 4,
            out_channels: 2,
            kernel: [2, 2],
            stride: [2, 2],
            dilation: [1, 1],
            padding: [0; 4],
            output_padding: [0; 2],
            groups: 1,
        };
        assert!(t.output_shape(input.shape()).is_ok());
        assert!(ConvTransposeSpec { output_padding: [2, 0], ..t.clone() }.output_shape(input.shape()).is_err());
        assert!(ConvTransposeSpec { padding: [5, 0, 5, 0], ..t.clone() }.output_shape(input.shape()).is_err());
        assert!(ConvTransposeSpec { padding: [usize::MAX, 0, 5, 0], ..t }.output_shape(input.shape()).is_err());
    }
}
