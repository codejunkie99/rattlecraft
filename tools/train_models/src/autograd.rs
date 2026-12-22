//! Reverse-mode gradients for the layers that the networks use, and the Adam optimizer.

use rattlecraft_engine::studio5::neural::conv::{ConvSpec, ConvTransposeSpec, conv_transpose2d, conv2d};
use rattlecraft_engine::studio5::neural::graph::{Graph, Op};
use rattlecraft_engine::studio5::neural::layers::{self, Activation, Binary};
use rattlecraft_engine::studio5::neural::padding::{PadMode, Padding, SourceRows};
use rattlecraft_engine::studio5::neural::tensor::Tensor;

/// One gradient array for each weight array of the graph.
pub type Gradients = Vec<Vec<f32>>;

/// Computes the gradient of the loss for all weights. `values` has the results of all layers from
/// [`Graph::run_all`], and `seed` is the gradient of the loss for the network output.
pub fn backward(graph: &Graph, values: &[Tensor], seed: Tensor) -> Result<Gradients, String> {
    let mut out: Gradients = graph.params.iter().map(|p| vec![0.0; p.data.len()]).collect();
    // A value needs a gradient if a weight has an effect on it.
    let mut needed = vec![false; values.len()];
    for (i, node) in graph.nodes.iter().enumerate() {
        let has_weights = matches!(node.op, Op::Conv2d { .. } | Op::ConvTranspose2d { .. } | Op::Prelu { .. });
        needed[i + 1] = has_weights || node.inputs.iter().any(|&v| needed[v]);
    }
    let mut grads: Vec<Option<Tensor>> = vec![None; values.len()];
    grads[graph.output] = Some(seed);
    for (i, node) in graph.nodes.iter().enumerate().rev() {
        let Some(g) = grads[i + 1].take() else { continue };
        let input = |k: usize| &values[node.inputs[k]];
        let mut send = |k: usize, t: Tensor| -> Result<(), String> {
            let slot = &mut grads[node.inputs[k]];
            *slot = Some(match slot.take() {
                Some(old) => layers::binary_in_place(old, &t, Binary::Add)?,
                None => t,
            });
            Ok(())
        };
        let first_needed = node.inputs.first().is_some_and(|&v| needed[v]);
        match &node.op {
            Op::Conv2d { spec, weight, bias } => {
                if spec.groups != 1 || spec.mode != PadMode::Zeros {
                    return Err("Only convolutions with one group and zero padding have gradients".into());
                }
                correlate(&g, input(0), spec.padding, spec.stride, spec.dilation, spec.kernel, &mut out[*weight])?;
                if let Some(b) = bias {
                    channel_sums(&g, &mut out[*b]);
                }
                if first_needed {
                    let s = input(0).shape();
                    let back = ConvTransposeSpec {
                        in_channels: spec.out_channels,
                        out_channels: spec.in_channels,
                        kernel: spec.kernel,
                        stride: spec.stride,
                        dilation: spec.dilation,
                        padding: spec.padding,
                        output_padding: [0, 1].map(|a| {
                            let (size, pad) = ([s.h, s.w][a], spec.padding[a] + spec.padding[a + 2]);
                            (size + pad - spec.dilation[a] * (spec.kernel[a] - 1) - 1) % spec.stride[a]
                        }),
                        groups: 1,
                    };
                    send(0, conv_transpose2d(&g, &graph.params[*weight].data, None, &back)?)?;
                }
            }
            Op::ConvTranspose2d { spec, weight, bias } => {
                if spec.groups != 1 || spec.output_padding != [0, 0] {
                    return Err("Only transposed convolutions with one group and no output padding have gradients".into());
                }
                correlate(input(0), &g, spec.padding, spec.stride, spec.dilation, spec.kernel, &mut out[*weight])?;
                if let Some(b) = bias {
                    channel_sums(&g, &mut out[*b]);
                }
                if first_needed {
                    let back = ConvSpec {
                        in_channels: spec.out_channels,
                        out_channels: spec.in_channels,
                        kernel: spec.kernel,
                        stride: spec.stride,
                        dilation: spec.dilation,
                        padding: spec.padding,
                        mode: PadMode::Zeros,
                        groups: 1,
                    };
                    send(0, conv2d(&g, &graph.params[*weight].data, None, &back)?)?;
                }
            }
            Op::Prelu { slope } => {
                let slopes = &graph.params[*slope].data;
                let (x, w) = (input(0), g.shape().w);
                let mut g = g;
                let channels = g.shape().c;
                for (row, (gr, xr)) in g.data_mut().chunks_exact_mut(w).zip(x.data().chunks_exact(w)).enumerate() {
                    let c = if slopes.len() == 1 { 0 } else { row % channels };
                    let mut sum = 0.0;
                    for (d, v) in gr.iter_mut().zip(xr) {
                        if *v <= 0.0 {
                            sum += *d * v;
                            *d *= slopes[c];
                        }
                    }
                    out[*slope][c] += sum;
                }
                if first_needed {
                    send(0, g)?;
                }
            }
            _ if !first_needed && !node.inputs.iter().any(|&v| needed[v]) => {}
            Op::Activation(a) => {
                let mut g = g;
                let pairs = g.data_mut().iter_mut().zip(input(0).data());
                match *a {
                    Activation::Relu => pairs.for_each(|(d, v)| *d = if *v > 0.0 { *d } else { 0.0 }),
                    Activation::LeakyRelu { slope } => pairs.for_each(|(d, v)| *d = if *v > 0.0 { *d } else { *d * slope }),
                    Activation::Scale { factor, .. } => pairs.for_each(|(d, _)| *d *= factor),
                    _ => return Err(format!("{a:?} has no gradient here")),
                }
                send(0, g)?;
            }
            Op::Binary(op) => {
                if input(0).shape() != input(1).shape() {
                    return Err("Only equal shapes have gradients".into());
                }
                let (first, second) = match op {
                    Binary::Add => (g.clone(), g),
                    Binary::Sub => (g.clone(), layers::activate(g, Activation::Scale { factor: -1.0, offset: 0.0 })),
                    Binary::Mul => (layers::binary(&g, input(1), Binary::Mul)?, layers::binary(&g, input(0), Binary::Mul)?),
                };
                for (k, t) in [first, second].into_iter().enumerate() {
                    if needed[node.inputs[k]] {
                        send(k, t)?;
                    }
                }
            }
            Op::Concat => {
                let mut start = 0;
                for (k, &v) in node.inputs.iter().enumerate() {
                    let c = values[v].shape().c;
                    if needed[v] {
                        send(k, layers::slice_channels(&g, start, c)?)?;
                    }
                    start += c;
                }
            }
            Op::PixelShuffle(f) => send(0, layers::pixel_unshuffle(&g, *f)?)?,
            Op::PixelUnshuffle(f) => send(0, layers::pixel_shuffle(&g, *f)?)?,
            op => return Err(format!("The layer \"{}\" has no gradient: {op:?}", node.name)),
        }
    }
    Ok(out)
}

fn channel_sums(g: &Tensor, out: &mut [f32]) {
    let s = g.shape();
    for (row, values) in g.data().chunks_exact(s.w).enumerate() {
        out[row % s.c] += values.iter().sum::<f32>();
    }
}

/// `result[a][b][ky][kx] += sum of small[a][y][x] * large[b][y * stride + ky][x * stride + kx]`.
///
/// This is the gradient of the weights of a convolution (`small` is the gradient of the result
/// and `large` is the input) and of a transposed convolution (the other way round).
fn correlate(
    small: &Tensor,
    large: &Tensor,
    padding: Padding,
    stride: [usize; 2],
    dilation: [usize; 2],
    kernel: [usize; 2],
    result: &mut [f32],
) -> Result<(), String> {
    let (s, l) = (small.shape(), large.shape());
    let src = SourceRows::new(large, padding, PadMode::Zeros, stride[1])?;
    let taps = kernel[0] * kernel[1];
    // The place of the first value of each tap relative to the channel row.
    let mut offsets = Vec::with_capacity(taps);
    for ky in 0..kernel[0] {
        for column in (0..kernel[1]).map(|kx| kx * dilation[1]) {
            offsets.push(ky * dilation[0] * l.c * src.row_len + column % stride[1] * src.part_len + column / stride[1]);
        }
    }
    for n in 0..s.n {
        for y in 0..s.h {
            let first = (n * src.rows + y * stride[0]) * l.c * src.row_len;
            for a in 0..s.c {
                let g = small.row(n, a, y);
                for b in 0..l.c {
                    let start = first + b * src.row_len;
                    let target = &mut result[(a * l.c + b) * taps..(a * l.c + b + 1) * taps];
                    for (offsets, target) in offsets.chunks(3).zip(target.chunks_mut(3)) {
                        let row = |k: usize| &src.data[start + offsets[k]..start + offsets[k] + s.w];
                        match target {
                            [t0, t1, t2] => {
                                let d = dots3(g, row(0), row(1), row(2));
                                *t0 += d[0];
                                *t1 += d[1];
                                *t2 += d[2];
                            }
                            _ => target.iter_mut().enumerate().for_each(|(k, t)| *t += dots3(g, row(k), row(k), row(k))[0]),
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

const LANES: usize = 8;

fn multiply_add(sum: f32, a: f32, b: f32) -> f32 {
    if cfg!(target_feature = "fma") { a.mul_add(b, sum) } else { sum + a * b }
}

/// The dot products of `g` with three rows. The sums have eight parts, so the compiler can use
/// vector registers.
#[inline(never)]
fn dots3(g: &[f32], a: &[f32], b: &[f32], c: &[f32]) -> [f32; 3] {
    let n = g.len();
    let (a, b, c) = (&a[..n], &b[..n], &c[..n]);
    let mut sums = [[0.0f32; LANES]; 3];
    let whole = n / LANES * LANES;
    for i in (0..whole).step_by(LANES) {
        let (g, a, b, c) = (&g[i..i + LANES], &a[i..i + LANES], &b[i..i + LANES], &c[i..i + LANES]);
        for l in 0..LANES {
            sums[0][l] = multiply_add(sums[0][l], g[l], a[l]);
            sums[1][l] = multiply_add(sums[1][l], g[l], b[l]);
            sums[2][l] = multiply_add(sums[2][l], g[l], c[l]);
        }
    }
    let mut out = sums.map(|s| s.iter().sum::<f32>());
    for i in whole..n {
        out[0] += g[i] * a[i];
        out[1] += g[i] * b[i];
        out[2] += g[i] * c[i];
    }
    out
}

/// The Adam optimizer with an average of the weights over the last steps.
pub struct Adam {
    m: Gradients,
    v: Gradients,
    /// The moving average of the weights. It has less noise than the last weights.
    pub average: Gradients,
    step: i32,
}

impl Adam {
    pub fn new(graph: &Graph) -> Self {
        let zeros = || graph.params.iter().map(|p| vec![0.0; p.data.len()]).collect::<Gradients>();
        Self { m: zeros(), v: zeros(), average: graph.params.iter().map(|p| p.data.to_vec()).collect(), step: 0 }
    }

    /// Changes the weights of the graph. The gradient is limited to the norm `clip`.
    pub fn step(&mut self, graph: &mut Graph, g: &Gradients, rate: f32, clip: f32) -> f32 {
        const B1: f32 = 0.9;
        const B2: f32 = 0.999;
        self.step += 1;
        let norm = g.iter().flatten().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt() as f32;
        let factor = if norm > clip { clip / norm } else { 1.0 };
        let (c1, c2) = (1.0 - B1.powi(self.step), 1.0 - B2.powi(self.step));
        let decay = (1.0 - 1.0 / (1.0 + self.step as f32 / 10.0)).min(0.999);
        for (i, p) in graph.params.iter_mut().enumerate() {
            let w = std::sync::Arc::make_mut(&mut p.data);
            for (j, w) in w.iter_mut().enumerate() {
                let d = g[i][j] * factor;
                let (m, v) = (&mut self.m[i][j], &mut self.v[i][j]);
                *m = B1 * *m + (1.0 - B1) * d;
                *v = B2 * *v + (1.0 - B2) * d * d;
                *w -= rate * (*m / c1) / ((*v / c2).sqrt() + 1e-8);
                let a = &mut self.average[i][j];
                *a = decay * *a + (1.0 - decay) * *w;
            }
        }
        norm
    }

    /// The graph with the average weights.
    pub fn averaged(&self, graph: &Graph) -> Graph {
        let mut out = graph.clone();
        for (p, a) in out.params.iter_mut().zip(&self.average) {
            p.data = std::sync::Arc::new(a.clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;
    use rattlecraft_engine::studio5::neural::graph::{Weight, Weights};
    use rattlecraft_engine::studio5::neural::tensor::Shape;
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn random(r: &mut Rng, n: usize) -> Vec<f32> {
        // Values with a distance from zero, so that a small change does not cross the corner of
        // an activation.
        (0..n).map(|_| r.range(0.1, 1.0) * if r.chance(0.5) { 1.0 } else { -1.0 }).collect()
    }

    /// Compares the gradients of all weights with central differences. The loss is the sum of
    /// all output values with random factors.
    fn check(nodes: Value, shapes: &[(&str, &[usize])], input: Shape) {
        let mut r = Rng::new(7);
        let mut weights = Weights::new();
        for (name, shape) in shapes {
            let data = random(&mut r, shape.iter().product());
            weights.insert(name.to_string(), Weight { shape: shape.to_vec(), data: Arc::new(data) });
        }
        let graph = Graph::from_json(&json!({"inputChannels": input.c, "nodes": nodes}), &weights).unwrap();
        let x = Tensor::from_nchw(input, &random(&mut r, input.count().unwrap())).unwrap();
        let values = graph.run_all(x.clone()).unwrap();
        let shape = values[graph.output].shape();
        let factors = Tensor::from_nchw(shape, &random(&mut r, shape.count().unwrap())).unwrap();
        let loss = |g: &Graph| -> f64 {
            let v = g.run_all(x.clone()).unwrap();
            v[g.output].data().iter().zip(factors.data()).map(|(a, b)| *a as f64 * *b as f64).sum()
        };
        let grads = backward(&graph, &values, factors.clone()).unwrap();
        let scale = grads.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
        assert!(scale > 0.0);
        let h = 1.0 / 256.0;
        for (i, p) in graph.params.iter().enumerate() {
            for j in 0..p.data.len() {
                let at = |d: f32| {
                    let mut g = graph.clone();
                    Arc::make_mut(&mut g.params[i].data)[j] += d;
                    loss(&g)
                };
                let numeric = (at(h) - at(-h)) / (2.0 * h as f64);
                let e = (numeric - grads[i][j] as f64).abs();
                assert!(e < 4e-3 * scale, "{}[{j}]: {} is not {numeric}", p.name, grads[i][j]);
            }
        }
    }

    #[test]
    fn convolution_gradients_equal_central_differences() {
        for (k, stride, padding, dilation) in [(3, 1, 1, 1), (3, 2, 1, 1), (2, 2, 0, 1), (5, 1, 2, 1), (1, 1, 0, 1), (3, 1, 2, 2), (4, 3, 1, 1)] {
            let second = json!({"op": "conv2d", "weight": "b", "bias": "bb", "stride": stride, "padding": padding, "dilation": dilation});
            check(
                json!([{"op": "conv2d", "weight": "a", "bias": "ab", "padding": 1}, second]),
                &[("a", &[3, 2, 3, 3]), ("ab", &[3]), ("b", &[2, 3, k, k]), ("bb", &[2])],
                Shape::new(1, 2, 9, 10),
            );
        }
    }

    #[test]
    fn transposed_convolution_gradients_equal_central_differences() {
        for (k, stride, padding) in [(2, 2, 0), (4, 2, 1), (3, 1, 1), (5, 3, 1)] {
            check(
                json!([
                    {"op": "conv2d", "weight": "a", "padding": 1},
                    {"op": "convTranspose2d", "weight": "b", "bias": "bb", "stride": stride, "padding": padding},
                ]),
                &[("a", &[3, 2, 3, 3]), ("b", &[3, 2, k, k]), ("bb", &[2])],
                Shape::new(1, 2, 5, 12),
            );
        }
    }

    #[test]
    fn a_network_with_all_other_layers_has_correct_gradients() {
        let nodes = json!([
            {"name": "small", "op": "pixelUnshuffle", "factor": 2},
            {"name": "head", "op": "conv2d", "weight": "a", "bias": "ab", "padding": 1},
            {"name": "slope", "op": "prelu", "weight": "p"},
            {"name": "single", "op": "prelu", "weight": "q"},
            {"name": "leaky", "op": "leakyRelu", "slope": 0.2, "inputs": ["head"]},
            {"name": "scaled", "op": "scale", "factor": 0.5, "offset": 0.1},
            {"name": "sum", "op": "add", "inputs": ["single", "scaled"]},
            {"name": "product", "op": "mul", "inputs": ["sum", "leaky"]},
            {"name": "difference", "op": "sub", "inputs": ["product", "head"]},
            {"name": "joined", "op": "concat", "inputs": ["difference", "small", "head"]},
            {"name": "tail", "op": "conv2d", "weight": "c", "padding": 1},
            {"name": "large", "op": "pixelShuffle", "factor": 2},
            {"name": "out", "op": "add", "inputs": ["large", "input"]},
        ]);
        check(nodes, &[("a", &[4, 4, 3, 3]), ("ab", &[4]), ("p", &[4]), ("q", &[1]), ("c", &[4, 12, 3, 3])], Shape::new(1, 1, 8, 12));
    }

    #[test]
    fn adam_finds_the_minimum_of_a_simple_problem() {
        let weights: Weights = [("w".to_string(), Weight { shape: vec![1, 1, 1, 1], data: Arc::new(vec![-3.0]) })].into();
        let mut g = Graph::from_json(&json!({"inputChannels": 1, "nodes": [{"op": "conv2d", "weight": "w"}]}), &weights).unwrap();
        let mut adam = Adam::new(&g);
        let x = Tensor::filled(Shape::new(1, 1, 1, 1), 1.0).unwrap();
        for _ in 0..2000 {
            // The loss is (w - 2)^2.
            let v = g.run_all(x.clone()).unwrap();
            let seed = Tensor::filled(x.shape(), 2.0 * (v[1].data()[0] - 2.0)).unwrap();
            let d = backward(&g, &v, seed).unwrap();
            adam.step(&mut g, &d, 0.01, 100.0);
        }
        assert!((g.params[0].data[0] - 2.0).abs() < 1e-3);
        assert!((adam.averaged(&g).params[0].data[0] - 2.0).abs() < 1e-2);
    }
}
