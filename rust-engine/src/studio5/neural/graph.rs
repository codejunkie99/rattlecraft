//! The description of a network: the layers, their weights and their connections.
//!
//! A graph is a list of layers in the order of execution. Each layer reads the results of
//! earlier layers, so a cycle is not possible. The JSON form is part of a model package. The
//! page `docs/studio5/neural.md` lists all layers with their attributes.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Map, Value};

use super::control::Control;
use super::conv::{ConvSpec, ConvTransposeSpec, conv_transpose2d, conv2d, extent};
use super::layers::{self, Activation, AttentionSpec, AttentionWeights, Binary, PoolKind, PoolSpec, Ratio, ResizeMode, ResizeSpec};
use super::padding::{PadMode, Padding, pad, padded_shape};
use super::tensor::{Shape, Tensor};

pub const MAX_LAYERS: usize = 4096;
pub const MAX_CHANNELS: usize = 1 << 16;

/// All layer types of the JSON form.
pub const LAYER_TYPES: &[&str] = &[
    "conv2d",
    "convTranspose2d",
    "linear",
    "relu",
    "leakyRelu",
    "prelu",
    "gelu",
    "sigmoid",
    "silu",
    "tanh",
    "softmax",
    "clip",
    "scale",
    "add",
    "sub",
    "mul",
    "concat",
    "sliceChannels",
    "flatten",
    "pixelShuffle",
    "pixelUnshuffle",
    "batchNorm",
    "layerNorm",
    "groupNorm",
    "maxPool",
    "avgPool",
    "globalAvgPool",
    "globalMaxPool",
    "resize",
    "pad",
    "windowAttention",
    "constant",
];

/// A named array of weights.
#[derive(Clone, Debug, PartialEq)]
pub struct Weight {
    pub shape: Vec<usize>,
    pub data: Arc<Vec<f32>>,
}

/// All weights of a model by name.
pub type Weights = BTreeMap<String, Weight>;

/// The index of a weight in [`Graph::params`].
pub type ParamId = usize;

/// The index of a value: 0 is the input of the network, and `i + 1` is the result of layer `i`.
pub type ValueId = usize;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Conv2d {
        spec: ConvSpec,
        weight: ParamId,
        bias: Option<ParamId>,
    },
    ConvTranspose2d {
        spec: ConvTransposeSpec,
        weight: ParamId,
        bias: Option<ParamId>,
    },
    Activation(Activation),
    Prelu {
        slope: ParamId,
    },
    Softmax,
    Binary(Binary),
    Concat,
    SliceChannels {
        start: usize,
        count: usize,
    },
    Flatten,
    PixelShuffle(usize),
    PixelUnshuffle(usize),
    /// Batch normalization with fixed statistics: a factor and an offset for each channel.
    ChannelAffine {
        factor: Vec<f32>,
        offset: Vec<f32>,
    },
    LayerNorm {
        eps: f32,
        weight: Option<ParamId>,
        bias: Option<ParamId>,
    },
    GroupNorm {
        groups: usize,
        eps: f32,
        weight: Option<ParamId>,
        bias: Option<ParamId>,
    },
    Pool(PoolSpec),
    GlobalPool {
        average: bool,
    },
    Resize(ResizeSpec),
    Pad {
        padding: Padding,
        mode: PadMode,
    },
    WindowAttention {
        spec: AttentionSpec,
        qkv: ParamId,
        qkv_bias: Option<ParamId>,
        proj: ParamId,
        proj_bias: Option<ParamId>,
        relative_position: Option<ParamId>,
    },
    /// A stored tensor with the shape 1, c, h, w.
    Constant {
        value: ParamId,
        shape: Shape,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub op: Op,
    pub inputs: Vec<ValueId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub shape: Vec<usize>,
    pub data: Arc<Vec<f32>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub input_channels: usize,
    pub nodes: Vec<Node>,
    pub output: ValueId,
    pub params: Vec<Param>,
    /// For each value, the last layer that reads it.
    last_use: Vec<usize>,
}

/// The sizes of one run.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The shape of the input and of each layer result.
    pub shapes: Vec<Shape>,
    /// The largest quantity of memory for tensors at one time.
    pub peak_bytes: usize,
    /// The approximate number of multiplications.
    pub cost: u64,
    layer_cost: Vec<u64>,
}

impl Plan {
    pub fn output(&self, graph: &Graph) -> Shape {
        self.shapes[graph.output]
    }
}

/// The part of the input that has an effect on one output pixel, for each axis (y, x).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    /// Input pixels before the position of the output pixel.
    pub before: [usize; 2],
    /// Input pixels after the position of the output pixel.
    pub after: [usize; 2],
    /// A tile must start at a multiple of this number of pixels.
    pub multiple: [usize; 2],
}

impl Graph {
    /// Reads the JSON form. `weights` has all weights of the model.
    pub fn from_json(json: &Value, weights: &Weights) -> Result<Self, String> {
        let map = json.as_object().ok_or("The graph must be a JSON object")?;
        let mut top = Attributes::new(map);
        let input_channels = top.count("inputChannels", None)?;
        if input_channels > MAX_CHANNELS {
            return Err(format!("The graph has more than {MAX_CHANNELS} input channels"));
        }
        let layers = top.get("nodes").and_then(Value::as_array).ok_or("The graph needs the array `nodes`")?;
        if layers.is_empty() || layers.len() > MAX_LAYERS {
            return Err(format!("The graph must have between 1 and {MAX_LAYERS} layers"));
        }
        let output_name = top.string("output")?;
        top.finish()?;

        let mut values: HashMap<String, ValueId> = HashMap::from([("input".to_string(), 0)]);
        let mut loader = Loader { weights, params: Vec::new(), ids: HashMap::new() };
        let mut nodes = Vec::with_capacity(layers.len());
        for (i, layer) in layers.iter().enumerate() {
            let map = layer.as_object().ok_or_else(|| format!("Layer {i} must be a JSON object"))?;
            let mut a = Attributes::new(map);
            let op_name = a.string("op").map_err(|e| format!("Layer {i}: {e}"))?.ok_or_else(|| format!("Layer {i} has no `op`"))?;
            let name = a.string("name").map_err(|e| format!("Layer {i}: {e}"))?.map_or_else(|| format!("layer{i}"), str::to_string);
            let context = |e: String| format!("Layer \"{name}\" ({op_name}): {e}");
            let inputs = read_inputs(&mut a, op_name, i, &values).map_err(context)?;
            let op = read_op(op_name, &mut a, &mut loader).map_err(context)?;
            a.finish().map_err(context)?;
            if values.insert(name.clone(), i + 1).is_some() {
                return Err(format!("Two layers have the name \"{name}\""));
            }
            nodes.push(Node { name, op, inputs });
        }
        let output = match output_name {
            None => nodes.len(),
            Some(n) => *values.get(n).ok_or_else(|| format!("The output \"{n}\" is not a layer"))?,
        };
        Self::new(input_channels, nodes, output, loader.params)
    }

    /// Checks the connections and finds the last use of each value.
    pub fn new(input_channels: usize, nodes: Vec<Node>, output: ValueId, params: Vec<Param>) -> Result<Self, String> {
        if output > nodes.len() {
            return Err("The output of the graph does not exist".into());
        }
        let mut last_use: Vec<usize> = (0..=nodes.len()).map(|v| v.saturating_sub(1)).collect();
        for (i, node) in nodes.iter().enumerate() {
            for &v in &node.inputs {
                if v > i {
                    return Err(format!("Layer \"{}\" reads a value that does not exist yet", node.name));
                }
                last_use[v] = i;
            }
        }
        last_use[output] = usize::MAX;
        Ok(Self { input_channels, nodes, output, params, last_use })
    }

    /// The number of weights that the layers use.
    pub fn param_count(&self) -> usize {
        self.params.iter().map(|p| p.data.len()).sum()
    }

    /// Checks all shapes for an input and computes the memory and the cost, without a run.
    pub fn plan(&self, input: Shape) -> Result<Plan, String> {
        if input.c != self.input_channels {
            return Err(format!("The network needs {} input channels, but the input has {}", self.input_channels, input.c));
        }
        if input.dims().contains(&0) {
            return Err(format!("The input {input} is empty"));
        }
        let mut shapes = vec![input];
        let mut layer_cost = Vec::with_capacity(self.nodes.len());
        let (mut live, mut peak) = (input.bytes()?, input.bytes()?);
        for (i, node) in self.nodes.iter().enumerate() {
            let inputs: Vec<Shape> = node.inputs.iter().map(|&v| shapes[v]).collect();
            let context = |e: String| format!("Layer \"{}\": {e}", node.name);
            let shape = node.op.output_shape(&inputs, &self.params).map_err(context)?;
            let bytes = shape.bytes().map_err(context)?;
            let scratch = node.op.scratch_bytes(&inputs).map_err(context)?;
            let new = if self.runs_in_place(i, &inputs, shape) { 0 } else { bytes };
            let needed = live.checked_add(new).and_then(|v| v.checked_add(scratch)).ok_or("The network is too large")?;
            peak = peak.max(needed);
            live += new;
            let mut freed = self.released(i);
            if new == 0 {
                // The first input became the result.
                freed.retain(|&v| v != node.inputs[0]);
            }
            live -= freed.iter().map(|&v| shapes[v].bytes().unwrap_or(0)).sum::<usize>();
            shapes.push(shape);
            if self.last_use[i + 1] == i && self.output != i + 1 {
                // Nothing reads this result.
                live -= bytes;
            }
            layer_cost.push(node.op.cost(&inputs, shape));
        }
        let cost = layer_cost.iter().fold(0u64, |a, &b| a.saturating_add(b));
        Ok(Plan { shapes, peak_bytes: peak, cost, layer_cost })
    }

    /// The values that no layer after `i` reads. Each value is in the list one time.
    fn released(&self, i: usize) -> Vec<ValueId> {
        let mut out: Vec<ValueId> = self.nodes[i].inputs.iter().copied().filter(|&v| self.last_use[v] == i).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// True if layer `i` writes its result into the memory of its first input.
    fn runs_in_place(&self, i: usize, inputs: &[Shape], output: Shape) -> bool {
        let node = &self.nodes[i];
        let Some(&first) = node.inputs.first() else { return false };
        if self.last_use[first] != i || inputs[0] != output {
            return false;
        }
        match node.op {
            Op::Activation(_) | Op::Prelu { .. } | Op::Softmax | Op::ChannelAffine { .. } => true,
            Op::LayerNorm { .. } | Op::GroupNorm { .. } => true,
            Op::Binary(_) => node.inputs[1] != first,
            _ => false,
        }
    }

    /// Runs the network. The result does not depend on the number of threads.
    pub fn run(&self, input: Tensor, control: &Control) -> Result<Tensor, String> {
        let plan = self.plan(input.shape())?;
        let mut values: Vec<Option<Tensor>> = vec![Some(input)];
        for (i, node) in self.nodes.iter().enumerate() {
            control.check()?;
            let shapes: Vec<Shape> = node.inputs.iter().map(|&v| plan.shapes[v]).collect();
            let missing = || format!("Layer \"{}\" reads a value that was removed", node.name);
            let result = if self.runs_in_place(i, &shapes, plan.shapes[i + 1]) {
                let first = values[node.inputs[0]].take().ok_or_else(missing)?;
                let second = match node.inputs.get(1) {
                    Some(&v) => Some(values[v].as_ref().ok_or_else(missing)?),
                    None => None,
                };
                node.op.run_in_place(first, second, &self.params)
            } else {
                let inputs = node.inputs.iter().map(|&v| values[v].as_ref()).collect::<Option<Vec<_>>>().ok_or_else(missing)?;
                node.op.run(&inputs, &self.params)
            };
            let result = result.map_err(|e| format!("Layer \"{}\": {e}", node.name))?;
            for v in self.released(i) {
                values[v] = None;
            }
            let needed = self.last_use[i + 1] != i || self.output == i + 1;
            values.push(needed.then_some(result));
            debug_assert!(values.iter().flatten().map(|t| t.data().len() * 4).sum::<usize>() <= plan.peak_bytes);
            control.advance(plan.layer_cost[i]);
        }
        values[self.output].take().ok_or_else(|| "The network has no result".to_string())
    }

    /// Runs the network and keeps the results of all layers. The training uses this function.
    pub fn run_all(&self, input: Tensor) -> Result<Vec<Tensor>, String> {
        self.plan(input.shape())?;
        let mut values = vec![input];
        for node in &self.nodes {
            let inputs: Vec<&Tensor> = node.inputs.iter().map(|&v| &values[v]).collect();
            let result = node.op.run(&inputs, &self.params).map_err(|e| format!("Layer \"{}\": {e}", node.name))?;
            values.push(result);
        }
        Ok(values)
    }

    /// The size of the output relative to the input for each axis (y, x).
    pub fn scale(&self) -> [Ratio; 2] {
        self.scales()[self.output]
    }

    fn scales(&self) -> Vec<[Ratio; 2]> {
        let mut out = vec![[Ratio::ONE; 2]];
        for node in &self.nodes {
            let input = node.inputs.first().map_or([Ratio::ONE; 2], |&v| out[v]);
            out.push([0, 1].map(|axis| node.op.scale(axis, input[axis])));
        }
        out
    }

    /// A tile must start at a multiple of this number of pixels (y, x). Then each layer has the
    /// same pixel grid in the tile and in the complete image. An image must have a multiple of
    /// this size if the network makes it smaller and larger again.
    pub fn multiple(&self) -> Result<[usize; 2], String> {
        let mut out = [1usize; 2];
        for (node, scales) in self.nodes.iter().zip(&self.scales()[1..]) {
            for axis in 0..2 {
                let s = scales[axis];
                let step = match &node.op {
                    // The window grid must also start at the same place.
                    Op::WindowAttention { spec, .. } => spec.window * s.den / layers::gcd(spec.window * s.den, s.num),
                    _ => s.den,
                };
                out[axis] = lcm(out[axis], step).ok_or("The strides of the network are too large")?;
            }
        }
        Ok(out)
    }

    /// The part of the input that one output pixel needs. `None` means that a layer reads the
    /// complete image, so a run in tiles cannot give the same result.
    pub fn reach(&self) -> Option<Reach> {
        let scales = self.scales();
        let mut spans = vec![[(0.0f64, 0.0f64); 2]];
        for node in &self.nodes {
            let mut span = [(0.0f64, 0.0f64); 2];
            for (axis, span) in span.iter_mut().enumerate() {
                for &v in &node.inputs {
                    // The size of one pixel of this value in input pixels.
                    let size = 1.0 / scales[v][axis].as_f64();
                    let (before, after) = node.op.span(axis)?;
                    span.0 = span.0.max(spans[v][axis].0 + before * size);
                    span.1 = span.1.max(spans[v][axis].1 + after * size);
                }
            }
            spans.push(span);
        }
        let up = |v: f64| (v - 1e-6).ceil().max(0.0) as usize;
        let s = spans[self.output];
        let multiple = self.multiple().ok()?;
        Some(Reach { before: [up(s[0].0), up(s[1].0)], after: [up(s[0].1), up(s[1].1)], multiple })
    }
}

fn lcm(a: usize, b: usize) -> Option<usize> {
    (a / layers::gcd(a, b).max(1)).checked_mul(b).filter(|&v| v <= 1 << 20)
}

impl Op {
    pub fn output_shape(&self, inputs: &[Shape], params: &[Param]) -> Result<Shape, String> {
        let first = inputs.first().copied();
        let one = || first.ok_or("The layer needs an input".to_string());
        let channels = |what: &str, id: Option<ParamId>, c: usize| match id {
            Some(p) if params[p].data.len() != c => Err(format!("The {what} has {} values for {c} channels", params[p].data.len())),
            _ => Ok(()),
        };
        match self {
            Op::Conv2d { spec, .. } => spec.output_shape(one()?),
            Op::ConvTranspose2d { spec, .. } => spec.output_shape(one()?),
            Op::Activation(_) | Op::Softmax => one(),
            Op::Prelu { slope } => {
                let s = one()?;
                if params[*slope].data.len() != 1 {
                    channels("slope", Some(*slope), s.c)?;
                }
                Ok(s)
            }
            Op::Binary(_) => match *inputs {
                [a, b] => layers::broadcast_shape(a, b),
                _ => Err("The layer needs two inputs".into()),
            },
            Op::Concat => layers::concat_shape(inputs),
            Op::SliceChannels { start, count } => layers::slice_channels_shape(one()?, *start, *count),
            Op::Flatten => {
                let s = one()?;
                let shape = Shape::new(s.n, s.c * s.h.checked_mul(s.w).ok_or("The tensor is too large")?, 1, 1);
                shape.count()?;
                Ok(shape)
            }
            Op::PixelShuffle(f) => layers::pixel_shuffle_shape(one()?, *f),
            Op::PixelUnshuffle(f) => layers::pixel_unshuffle_shape(one()?, *f),
            Op::ChannelAffine { factor, .. } => {
                let s = one()?;
                if factor.len() == s.c { Ok(s) } else { Err(format!("The layer has {} values for {} channels", factor.len(), s.c)) }
            }
            Op::LayerNorm { weight, bias, .. } => {
                let s = one()?;
                channels("weight", *weight, s.c)?;
                channels("bias", *bias, s.c)?;
                Ok(s)
            }
            Op::GroupNorm { groups, weight, bias, .. } => {
                let s = one()?;
                channels("weight", *weight, s.c)?;
                channels("bias", *bias, s.c)?;
                if *groups == 0 || s.c % groups != 0 {
                    return Err(format!("{groups} groups do not divide {} channels", s.c));
                }
                Ok(s)
            }
            Op::Pool(spec) => spec.output_shape(one()?),
            Op::GlobalPool { .. } => Ok(Shape { h: 1, w: 1, ..one()? }),
            Op::Resize(spec) => spec.output_shape(one()?),
            Op::Pad { padding, mode } => padded_shape(one()?, *padding, *mode),
            Op::WindowAttention { spec, qkv, qkv_bias, proj, proj_bias, relative_position } => {
                let s = one()?;
                spec.check(s.c)?;
                channels("weight `qkv`", Some(*qkv), 3 * s.c * s.c)?;
                channels("weight `qkvBias`", *qkv_bias, 3 * s.c)?;
                channels("weight `proj`", Some(*proj), s.c * s.c)?;
                channels("weight `projBias`", *proj_bias, s.c)?;
                let side = 2 * spec.window - 1;
                channels("weight `relativePosition`", *relative_position, side * side * spec.heads)?;
                Ok(s)
            }
            Op::Constant { shape, .. } => Ok(*shape),
        }
    }

    /// Memory that the layer needs in addition to the inputs and the result.
    fn scratch_bytes(&self, inputs: &[Shape]) -> Result<usize, String> {
        match (self, inputs.first()) {
            (Op::Conv2d { spec, .. }, Some(&s)) => spec.scratch_bytes(s),
            (Op::ConvTranspose2d { spec, .. }, Some(&s)) => spec.scratch_bytes(s),
            (Op::Resize(spec), Some(&s)) => spec.scratch_bytes(s),
            (Op::Flatten, Some(&s)) => s.bytes(),
            (Op::WindowAttention { spec, .. }, Some(&s)) => {
                let window = spec.window * spec.window * 3 * s.c * 4;
                Ok(window * rayon::current_num_threads())
            }
            _ => Ok(0),
        }
    }

    fn cost(&self, inputs: &[Shape], output: Shape) -> u64 {
        let values = |s: Shape| s.count().unwrap_or(0) as u64;
        let pixels = (output.n * output.h * output.w) as u64;
        match self {
            Op::Conv2d { spec, .. } => pixels.saturating_mul(spec.cost_per_pixel() as u64),
            Op::ConvTranspose2d { spec, .. } => pixels.saturating_mul(spec.cost_per_pixel() as u64),
            Op::Pool(p) => values(output).saturating_mul((p.kernel[0] * p.kernel[1]) as u64),
            Op::Resize(_) => values(output) * 4,
            Op::GlobalPool { .. } | Op::Flatten => inputs.first().map_or(0, |&s| values(s)),
            Op::Activation(Activation::Relu | Activation::LeakyRelu { .. } | Activation::Clip { .. } | Activation::Scale { .. }) => values(output),
            Op::Activation(_) | Op::Softmax => values(output) * 20,
            Op::WindowAttention { spec, .. } => {
                let c = output.c as u64;
                pixels.saturating_mul(4 * c * c + 2 * (spec.window * spec.window) as u64 * c)
            }
            _ => values(output),
        }
    }

    /// The size of the result relative to the network input, from the size of the layer input.
    fn scale(&self, axis: usize, input: Ratio) -> Ratio {
        let change = |num: usize, den: usize| Ratio { num: input.num * num, den: input.den * den }.reduced();
        match self {
            Op::Conv2d { spec, .. } => change(1, spec.stride[axis]),
            Op::ConvTranspose2d { spec, .. } => change(spec.stride[axis], 1),
            Op::PixelShuffle(f) => change(*f, 1),
            Op::PixelUnshuffle(f) => change(1, *f),
            Op::Pool(p) => change(1, p.stride[axis]),
            Op::Resize(r) => change(r.scale[axis].num, r.scale[axis].den),
            _ => input,
        }
    }

    /// The distance to the first and to the last input pixel that one output pixel reads, in
    /// pixels of the layer input. `None` means the complete image.
    fn span(&self, axis: usize) -> Option<(f64, f64)> {
        // At an edge, a mirrored pixel can be on the other side of the output pixel. Circular
        // padding reads the opposite edge of the image.
        let edges = |(before, after): (f64, f64), padding: &Padding, mode: PadMode| {
            let largest = padding[axis].max(padding[axis + 2]) as f64;
            match mode {
                PadMode::Circular if largest > 0.0 => None,
                PadMode::Reflect => Some((before.max(largest), after.max(largest))),
                _ => Some((before, after)),
            }
        };
        let window = |kernel: usize, dilation: usize, before: usize| {
            let e = extent(kernel, dilation) as f64 - 1.0;
            (before as f64, (e - before as f64).max(0.0))
        };
        Some(match self {
            Op::Conv2d { spec, .. } => {
                return edges(window(spec.kernel[axis], spec.dilation[axis], spec.padding[axis]), &spec.padding, spec.mode);
            }
            Op::Pool(p) => window(p.kernel[axis], 1, p.padding[axis]),
            Op::ConvTranspose2d { spec, .. } => {
                // Output pixel `o` reads the input pixels from `(o + padding - extent + 1) / stride`
                // to `(o + padding) / stride`.
                let (s, p) = (spec.stride[axis] as f64, spec.padding[axis] as f64);
                let e = extent(spec.kernel[axis], spec.dilation[axis]) as f64 - 1.0;
                (((e - p) / s).max(0.0), p / s)
            }
            // Output pixel `o` reads the input pixel `o / factor`, rounded down.
            Op::PixelShuffle(f) => (1.0 - 1.0 / *f as f64, 0.0),
            Op::PixelUnshuffle(f) => (0.0, *f as f64 - 1.0),
            Op::Resize(r) => {
                let half = 0.5 / r.scale[axis].as_f64() - 0.5;
                let taps = match r.mode {
                    ResizeMode::Nearest => return Some((1.0 - 1.0 / r.scale[axis].num as f64, 0.0)),
                    ResizeMode::Bilinear => 1.0,
                    ResizeMode::Bicubic { .. } => 2.0,
                };
                ((taps - half).max(0.0), (taps + half).max(0.0))
            }
            // Output pixel `o` is the input pixel `o - padding`.
            Op::Pad { padding, mode } => return edges((padding[axis] as f64, 0.0), padding, *mode),
            Op::WindowAttention { spec, .. } => (spec.window as f64 - 1.0, spec.window as f64 - 1.0),
            Op::GroupNorm { .. } | Op::GlobalPool { .. } | Op::Flatten => return None,
            Op::Constant { shape, .. } if (shape.h, shape.w) != (1, 1) => return None,
            _ => (0.0, 0.0),
        })
    }

    pub fn run(&self, inputs: &[&Tensor], params: &[Param]) -> Result<Tensor, String> {
        let data = |id: ParamId| params[id].data.as_slice();
        let optional = |id: Option<ParamId>| id.map(data);
        let first = || inputs.first().copied().ok_or("The layer needs an input");
        match self {
            Op::Conv2d { spec, weight, bias } => conv2d(first()?, data(*weight), optional(*bias), spec),
            Op::ConvTranspose2d { spec, weight, bias } => conv_transpose2d(first()?, data(*weight), optional(*bias), spec),
            Op::Activation(_) | Op::Prelu { .. } | Op::Softmax | Op::ChannelAffine { .. } | Op::LayerNorm { .. } | Op::GroupNorm { .. } => {
                self.run_in_place(first()?.clone(), None, params)
            }
            Op::Binary(op) => match *inputs {
                [a, b] => layers::binary(a, b, *op),
                _ => Err("The layer needs two inputs".into()),
            },
            Op::Concat => layers::concat(inputs),
            Op::SliceChannels { start, count } => layers::slice_channels(first()?, *start, *count),
            Op::Flatten => layers::flatten(first()?),
            Op::PixelShuffle(f) => layers::pixel_shuffle(first()?, *f),
            Op::PixelUnshuffle(f) => layers::pixel_unshuffle(first()?, *f),
            Op::Pool(spec) => layers::pool(first()?, spec),
            Op::GlobalPool { average } => layers::global_pool(first()?, *average),
            Op::Resize(spec) => layers::resize(first()?, spec),
            Op::Pad { padding, mode } => pad(first()?, *padding, *mode),
            Op::WindowAttention { spec, qkv, qkv_bias, proj, proj_bias, relative_position } => {
                let w = AttentionWeights {
                    qkv: data(*qkv),
                    qkv_bias: optional(*qkv_bias),
                    proj: data(*proj),
                    proj_bias: optional(*proj_bias),
                    relative_position: optional(*relative_position),
                };
                layers::window_attention(first()?, spec, &w)
            }
            Op::Constant { value, shape } => Tensor::from_nchw(*shape, data(*value)),
        }
    }

    /// Runs a layer that can write its result into the memory of its first input.
    fn run_in_place(&self, input: Tensor, second: Option<&Tensor>, params: &[Param]) -> Result<Tensor, String> {
        let data = |id: ParamId| params[id].data.as_slice();
        Ok(match self {
            Op::Activation(a) => layers::activate(input, *a),
            Op::Prelu { slope } => layers::prelu(input, data(*slope)),
            Op::Softmax => layers::softmax(input),
            Op::ChannelAffine { factor, offset } => layers::channel_affine(input, factor, offset),
            Op::LayerNorm { eps, weight, bias } => layers::layer_norm(input, *eps, weight.map(data), bias.map(data)),
            Op::GroupNorm { groups, eps, weight, bias } => layers::group_norm(input, *groups, *eps, weight.map(data), bias.map(data))?,
            Op::Binary(op) => layers::binary_in_place(input, second.ok_or("The layer needs two inputs")?, *op)?,
            _ => return Err("The layer cannot run in place".into()),
        })
    }
}

/// Reads the attributes of one JSON object and finds keys that nothing reads.
struct Attributes<'a> {
    map: &'a Map<String, Value>,
    used: Vec<&'static str>,
}

impl<'a> Attributes<'a> {
    fn new(map: &'a Map<String, Value>) -> Self {
        Self { map, used: Vec::new() }
    }

    fn get(&mut self, key: &'static str) -> Option<&'a Value> {
        self.used.push(key);
        self.map.get(key).filter(|v| !v.is_null())
    }

    fn finish(&self) -> Result<(), String> {
        match self.map.keys().find(|k| !self.used.contains(&k.as_str())) {
            Some(k) => Err(format!("The attribute `{k}` is not supported")),
            None => Ok(()),
        }
    }

    fn string(&mut self, key: &'static str) -> Result<Option<&'a str>, String> {
        self.get(key).map(|v| v.as_str().ok_or_else(|| format!("`{key}` must be a string"))).transpose()
    }

    fn count(&mut self, key: &'static str, default: Option<usize>) -> Result<usize, String> {
        match self.get(key) {
            Some(v) => whole(v).ok_or_else(|| format!("`{key}` must be a whole number")),
            None => default.ok_or_else(|| format!("`{key}` is missing")),
        }
    }

    fn float(&mut self, key: &'static str, default: f32) -> Result<f32, String> {
        match self.get(key) {
            Some(v) => v.as_f64().map(|f| f as f32).filter(|f| f.is_finite()).ok_or_else(|| format!("`{key}` must be a number")),
            None => Ok(default),
        }
    }

    fn flag(&mut self, key: &'static str, default: bool) -> Result<bool, String> {
        self.get(key).map_or(Ok(default), |v| v.as_bool().ok_or_else(|| format!("`{key}` must be true or false")))
    }

    /// One number for both axes, or `[y, x]`.
    fn pair(&mut self, key: &'static str, default: usize) -> Result<[usize; 2], String> {
        let Some(v) = self.get(key) else { return Ok([default; 2]) };
        let error = || format!("`{key}` must be a whole number or two whole numbers");
        if let Some(n) = whole(v) {
            return Ok([n; 2]);
        }
        match v.as_array().ok_or_else(error)?.as_slice() {
            [y, x] => Ok([whole(y).ok_or_else(error)?, whole(x).ok_or_else(error)?]),
            _ => Err(error()),
        }
    }

    /// One number, `[y, x]`, `[top, left, bottom, right]`, or `"same"` for a window with stride 1.
    fn padding(&mut self, key: &'static str, window: Option<[usize; 2]>) -> Result<Padding, String> {
        let Some(v) = self.get(key) else { return Ok([0; 4]) };
        let error = || format!("`{key}` must be a whole number, two or four whole numbers, or \"same\"");
        if v.as_str() == Some("same") {
            let [h, w] = window.ok_or_else(error)?;
            return Ok([(h - 1) / 2, (w - 1) / 2, h / 2, w / 2]);
        }
        if let Some(n) = whole(v) {
            return Ok([n; 4]);
        }
        let list = v.as_array().ok_or_else(error)?.iter().map(whole).collect::<Option<Vec<_>>>().ok_or_else(error)?;
        match list[..] {
            [y, x] => Ok([y, x, y, x]),
            [t, l, b, r] => Ok([t, l, b, r]),
            _ => Err(error()),
        }
    }

    fn pad_mode(&mut self, key: &'static str) -> Result<PadMode, String> {
        match self.string(key)? {
            None => Ok(PadMode::Zeros),
            Some(n) => PadMode::from_name(n).ok_or_else(|| format!("`{key}` must be one of: {}", PadMode::NAMES.join(", "))),
        }
    }
}

fn whole(v: &Value) -> Option<usize> {
    v.as_u64().filter(|&n| n <= u32::MAX as u64).map(|n| n as usize)
}

/// Finds weights by name and keeps those that the layers use.
struct Loader<'a> {
    weights: &'a Weights,
    params: Vec<Param>,
    ids: HashMap<String, ParamId>,
}

impl Loader<'_> {
    fn find(&mut self, a: &mut Attributes, key: &'static str) -> Result<Option<ParamId>, String> {
        let Some(name) = a.string(key)? else { return Ok(None) };
        if let Some(&id) = self.ids.get(name) {
            return Ok(Some(id));
        }
        let w = self.weights.get(name).ok_or_else(|| format!("The weight file has no tensor \"{name}\""))?;
        self.params.push(Param { name: name.to_string(), shape: w.shape.clone(), data: w.data.clone() });
        self.ids.insert(name.to_string(), self.params.len() - 1);
        Ok(Some(self.params.len() - 1))
    }

    fn need(&mut self, a: &mut Attributes, key: &'static str) -> Result<ParamId, String> {
        self.find(a, key)?.ok_or_else(|| format!("`{key}` is missing"))
    }

    /// A weight with a fixed number of dimensions. No dimension is 0 or very large.
    fn need_dims<const N: usize>(&mut self, a: &mut Attributes, key: &'static str) -> Result<(ParamId, [usize; N]), String> {
        let id = self.need(a, key)?;
        let p = &self.params[id];
        let dims: [usize; N] = p
            .shape
            .as_slice()
            .try_into()
            .map_err(|_| format!("The tensor \"{}\" has {} dimensions, but the layer needs {N}", p.name, p.shape.len()))?;
        if dims.iter().any(|&d| d == 0 || d > MAX_CHANNELS) {
            return Err(format!("The tensor \"{}\" has the unsupported shape {:?}", p.name, p.shape));
        }
        Ok((id, dims))
    }

    fn values(&mut self, a: &mut Attributes, key: &'static str) -> Result<Option<Arc<Vec<f32>>>, String> {
        Ok(self.find(a, key)?.map(|id| self.params[id].data.clone()))
    }
}

fn read_inputs(a: &mut Attributes, op: &str, index: usize, values: &HashMap<String, ValueId>) -> Result<Vec<ValueId>, String> {
    let limit = match op {
        "constant" => 0..=0,
        "add" | "sub" | "mul" => 2..=2,
        "concat" => 1..=64,
        _ => 1..=1,
    };
    let list = match a.get("inputs") {
        // A layer without `inputs` reads the result of the layer before it.
        None if limit == (1..=1) => return Ok(vec![index]),
        None if limit == (0..=0) => return Ok(Vec::new()),
        None => return Err("`inputs` is missing".into()),
        Some(v) => v.as_array().ok_or("`inputs` must be an array of names")?,
    };
    if !limit.contains(&list.len()) {
        return Err(format!("The layer cannot have {} inputs", list.len()));
    }
    list.iter()
        .map(|v| {
            let name = v.as_str().ok_or("`inputs` must be an array of names")?;
            values.get(name).copied().ok_or_else(|| format!("The input \"{name}\" is not an earlier layer"))
        })
        .collect()
}

fn read_op(name: &str, a: &mut Attributes, w: &mut Loader) -> Result<Op, String> {
    Ok(match name {
        "conv2d" => {
            let (weight, [out_channels, group_in, kh, kw]) = w.need_dims(a, "weight")?;
            let bias = w.find(a, "bias")?;
            let groups = a.count("groups", Some(1))?;
            let dilation = a.pair("dilation", 1)?;
            check_pair("dilation", dilation)?;
            let window = [extent(kh, dilation[0]), extent(kw, dilation[1])];
            let spec = ConvSpec {
                in_channels: group_in.checked_mul(groups).filter(|&c| c <= MAX_CHANNELS).ok_or("The layer has too many channels")?,
                out_channels,
                kernel: [kh, kw],
                stride: a.pair("stride", 1)?,
                dilation,
                padding: a.padding("padding", Some(window))?,
                mode: a.pad_mode("paddingMode")?,
                groups,
            };
            check_layer_weights(w, weight, spec.weight_count(), bias, out_channels)?;
            check_pair("stride", spec.stride)?;
            Op::Conv2d { spec, weight, bias }
        }
        "convTranspose2d" => {
            let (weight, [in_channels, group_out, kh, kw]) = w.need_dims(a, "weight")?;
            let bias = w.find(a, "bias")?;
            let groups = a.count("groups", Some(1))?;
            let spec = ConvTransposeSpec {
                in_channels,
                out_channels: group_out.checked_mul(groups).filter(|&c| c <= MAX_CHANNELS).ok_or("The layer has too many channels")?,
                kernel: [kh, kw],
                stride: a.pair("stride", 1)?,
                dilation: a.pair("dilation", 1)?,
                padding: a.padding("padding", None)?,
                output_padding: a.pair("outputPadding", 0)?,
                groups,
            };
            check_layer_weights(w, weight, spec.weight_count(), bias, spec.out_channels)?;
            check_pair("stride", spec.stride)?;
            check_pair("dilation", spec.dilation)?;
            Op::ConvTranspose2d { spec, weight, bias }
        }
        // A linear layer connects the channels of each pixel: a convolution with a 1x1 kernel.
        "linear" => {
            let (weight, [out_channels, in_channels]) = w.need_dims(a, "weight")?;
            let bias = w.find(a, "bias")?;
            check_layer_weights(w, weight, out_channels * in_channels, bias, out_channels)?;
            Op::Conv2d { spec: ConvSpec::same(in_channels, out_channels, 1), weight, bias }
        }
        "relu" => Op::Activation(Activation::Relu),
        "leakyRelu" => Op::Activation(Activation::LeakyRelu { slope: a.float("slope", 0.01)? }),
        "gelu" => match a.string("approximate")? {
            None | Some("none") => Op::Activation(Activation::Gelu),
            Some("tanh") => Op::Activation(Activation::GeluTanh),
            Some(_) => return Err("`approximate` must be \"none\" or \"tanh\"".into()),
        },
        "sigmoid" => Op::Activation(Activation::Sigmoid),
        "silu" => Op::Activation(Activation::Silu),
        "tanh" => Op::Activation(Activation::Tanh),
        "clip" => Op::Activation(Activation::Clip { min: a.float("min", f32::MIN)?, max: a.float("max", f32::MAX)? }),
        "scale" => Op::Activation(Activation::Scale { factor: a.float("factor", 1.0)?, offset: a.float("offset", 0.0)? }),
        "prelu" => Op::Prelu { slope: w.need(a, "weight")? },
        "softmax" => Op::Softmax,
        "add" => Op::Binary(Binary::Add),
        "sub" => Op::Binary(Binary::Sub),
        "mul" => Op::Binary(Binary::Mul),
        "concat" => Op::Concat,
        "sliceChannels" => Op::SliceChannels { start: a.count("start", Some(0))?, count: a.count("count", None)? },
        "flatten" => Op::Flatten,
        "pixelShuffle" => Op::PixelShuffle(factor(a)?),
        "pixelUnshuffle" => Op::PixelUnshuffle(factor(a)?),
        "batchNorm" => {
            let mean = w.values(a, "mean")?.ok_or("`mean` is missing")?;
            let variance = w.values(a, "variance")?.ok_or("`variance` is missing")?;
            let ones = || Arc::new(vec![1.0; mean.len()]);
            let weight = w.values(a, "weight")?.unwrap_or_else(ones);
            let bias = w.values(a, "bias")?.unwrap_or_else(|| Arc::new(vec![0.0; mean.len()]));
            let eps = a.float("eps", 1e-5)?;
            if [&variance, &weight, &bias].iter().any(|v| v.len() != mean.len()) {
                return Err("The weights of the layer have different sizes".into());
            }
            let factor: Vec<f32> = variance.iter().zip(weight.iter()).map(|(v, w)| w / (v + eps).sqrt()).collect();
            let offset = factor.iter().zip(mean.iter()).zip(bias.iter()).map(|((f, m), b)| b - f * m).collect();
            Op::ChannelAffine { factor, offset }
        }
        "layerNorm" => Op::LayerNorm { eps: a.float("eps", 1e-6)?, weight: w.find(a, "weight")?, bias: w.find(a, "bias")? },
        "groupNorm" => {
            Op::GroupNorm { groups: a.count("groups", None)?, eps: a.float("eps", 1e-5)?, weight: w.find(a, "weight")?, bias: w.find(a, "bias")? }
        }
        "maxPool" | "avgPool" => {
            let kernel = a.pair("kernel", 2)?;
            let stride = if a.get("stride").is_some() { a.pair("stride", 1)? } else { kernel };
            let padding = a.padding("padding", None)?;
            let kind = if name == "maxPool" { PoolKind::Max } else { PoolKind::Average { count_padding: a.flag("countPadding", true)? } };
            check_pair("kernel", kernel)?;
            check_pair("stride", stride)?;
            Op::Pool(PoolSpec { kind, kernel, stride, padding })
        }
        "globalAvgPool" => Op::GlobalPool { average: true },
        "globalMaxPool" => Op::GlobalPool { average: false },
        "resize" => {
            let mode = match a.string("mode")?.unwrap_or("bilinear") {
                "nearest" => ResizeMode::Nearest,
                "bilinear" => ResizeMode::Bilinear,
                "bicubic" => ResizeMode::Bicubic { a: a.float("cubicA", -0.75)? },
                _ => return Err("`mode` must be \"nearest\", \"bilinear\" or \"bicubic\"".into()),
            };
            let error = "`scale` must be a number or two numbers with a simple fraction, from 1/64 to 64";
            let ratio = |v: &Value| v.as_f64().and_then(Ratio::from_f64).ok_or(error);
            let scale = match a.get("scale").ok_or("`scale` is missing")? {
                Value::Array(list) => match list.as_slice() {
                    [y, x] => [ratio(y)?, ratio(x)?],
                    _ => return Err(error.into()),
                },
                v => [ratio(v)?; 2],
            };
            Op::Resize(ResizeSpec { mode, scale })
        }
        "pad" => Op::Pad { padding: a.padding("padding", None)?, mode: a.pad_mode("mode")? },
        "windowAttention" => {
            let spec = AttentionSpec { window: a.count("window", None)?, shift: a.count("shift", Some(0))?, heads: a.count("heads", Some(1))? };
            let (qkv, [rows, channels]) = w.need_dims(a, "qkv")?;
            let (proj, dims) = w.need_dims(a, "proj")?;
            spec.check(channels)?;
            if channels > 4096 || rows != 3 * channels || dims != [channels; 2] {
                return Err("`qkv` must have the shape [3 * channels, channels], and `proj` [channels, channels]".into());
            }
            Op::WindowAttention {
                spec,
                qkv,
                qkv_bias: w.find(a, "qkvBias")?,
                proj,
                proj_bias: w.find(a, "projBias")?,
                relative_position: w.find(a, "relativePosition")?,
            }
        }
        "constant" => {
            let value = w.need(a, "value")?;
            // A short shape means the last dimensions, as in the usual broadcast rules.
            let dims = &w.params[value].shape;
            if dims.len() > 4 || dims.contains(&0) {
                return Err(format!("A constant cannot have the shape {dims:?}"));
            }
            let mut full = [1; 4];
            full[4 - dims.len()..].copy_from_slice(dims);
            Op::Constant { value, shape: Shape::new(full[0], full[1], full[2], full[3]) }
        }
        _ => return Err(format!("This layer type is not supported. Supported types: {}", LAYER_TYPES.join(", "))),
    })
}

fn factor(a: &mut Attributes) -> Result<usize, String> {
    let f = a.count("factor", None)?;
    if (1..=64).contains(&f) { Ok(f) } else { Err("`factor` must be between 1 and 64".into()) }
}

fn check_pair(name: &str, v: [usize; 2]) -> Result<(), String> {
    let max = super::conv::MAX_WINDOW;
    if v.iter().all(|n| (1..=max).contains(n)) { Ok(()) } else { Err(format!("`{name}` must be between 1 and {max}")) }
}

fn check_layer_weights(w: &Loader, weight: ParamId, count: usize, bias: Option<ParamId>, out_channels: usize) -> Result<(), String> {
    let size = |id: ParamId| w.params[id].data.len();
    if size(weight) != count {
        return Err(format!("The layer needs {count} weights, but \"{}\" has {}", w.params[weight].name, size(weight)));
    }
    match bias {
        Some(b) if size(b) != out_channels => {
            Err(format!("The layer needs {out_channels} bias values, but \"{}\" has {}", w.params[b].name, size(b)))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::reference::Values;
    use super::*;
    use serde_json::json;

    pub fn weights(list: &[(&str, &[usize], &[f32])]) -> Weights {
        list.iter().map(|(name, shape, data)| (name.to_string(), Weight { shape: shape.to_vec(), data: Arc::new(data.to_vec()) })).collect()
    }

    fn run(graph: &Graph, input: &Tensor) -> Result<Tensor, String> {
        graph.run(input.clone(), &Control::default())
    }

    #[test]
    fn a_network_with_a_skip_connection_gives_the_known_result() {
        let w = weights(&[("k", &[1, 1, 1, 3], &[1.0, 2.0, 3.0]), ("b", &[1], &[-20.0])]);
        let json = json!({
            "inputChannels": 1,
            "nodes": [
                {"name": "blur", "op": "conv2d", "weight": "k", "bias": "b", "padding": "same"},
                {"name": "act", "op": "relu"},
                {"name": "sum", "op": "add", "inputs": ["act", "input"]},
            ],
        });
        let g = Graph::from_json(&json, &w).unwrap();
        let x = Tensor::from_nchw(Shape::new(1, 1, 1, 4), &[1.0, 2.0, 3.0, 4.0]).unwrap();
        // Convolution: 8, 14, 20, 11. With the bias and the ReLU: 0, 0, 0, 0.
        assert_eq!(run(&g, &x).unwrap().to_nchw(), [1.0, 2.0, 3.0, 4.0]);
        let x = Tensor::from_nchw(Shape::new(1, 1, 1, 4), &[4.0, 5.0, 6.0, 7.0]).unwrap();
        // Convolution: 23, 32, 38, 20.
        assert_eq!(run(&g, &x).unwrap().to_nchw(), [7.0, 17.0, 24.0, 7.0]);
        assert_eq!(g.param_count(), 4);
        assert_eq!(g.reach(), Some(Reach { before: [0, 1], after: [0, 1], multiple: [1, 1] }));
        assert_eq!(g.run_all(x.clone()).unwrap()[g.output], run(&g, &x).unwrap());
    }

    /// One small example of each layer type with an input of 8 channels.
    fn examples() -> Vec<Value> {
        vec![
            json!({"op": "conv2d", "weight": "conv", "bias": "eight", "padding": [1, 1], "groups": 2, "stride": 2, "dilation": 1, "paddingMode": "reflect"}),
            json!({"op": "convTranspose2d", "weight": "up", "bias": "four", "stride": 2, "padding": 1, "outputPadding": 1, "dilation": 1, "groups": 1}),
            json!({"op": "linear", "weight": "matrix", "bias": "eight"}),
            json!({"op": "relu"}),
            json!({"op": "leakyRelu", "slope": 0.2}),
            json!({"op": "prelu", "weight": "eight"}),
            json!({"op": "gelu", "approximate": "tanh"}),
            json!({"op": "gelu"}),
            json!({"op": "sigmoid"}),
            json!({"op": "silu"}),
            json!({"op": "tanh"}),
            json!({"op": "softmax"}),
            json!({"op": "clip", "min": -0.5, "max": 0.5}),
            json!({"op": "scale", "factor": 2.0, "offset": 1.0}),
            json!({"op": "add", "inputs": ["input", "input"]}),
            json!({"op": "sub", "inputs": ["input", "input"]}),
            json!({"op": "mul", "inputs": ["input", "input"]}),
            json!({"op": "concat", "inputs": ["input", "input", "input"]}),
            json!({"op": "sliceChannels", "start": 2, "count": 3}),
            json!({"op": "flatten"}),
            json!({"op": "pixelShuffle", "factor": 2}),
            json!({"op": "pixelUnshuffle", "factor": 2}),
            json!({"op": "batchNorm", "mean": "eight", "variance": "ones", "weight": "eight", "bias": "eight", "eps": 0.001}),
            json!({"op": "layerNorm", "weight": "eight", "bias": "eight", "eps": 0.001}),
            json!({"op": "groupNorm", "groups": 4, "weight": "eight", "bias": "eight"}),
            json!({"op": "maxPool", "kernel": 3, "stride": 2, "padding": 1}),
            json!({"op": "avgPool", "kernel": [2, 4], "countPadding": false}),
            json!({"op": "globalAvgPool"}),
            json!({"op": "globalMaxPool"}),
            json!({"op": "resize", "mode": "bicubic", "cubicA": -0.5, "scale": [2, 0.5]}),
            json!({"op": "resize", "mode": "nearest", "scale": 3}),
            json!({"op": "pad", "padding": [0, 1, 2, 3], "mode": "circular"}),
            json!({"op": "windowAttention", "window": 4, "shift": 2, "heads": 2, "qkv": "qkv", "qkvBias": "qkvBias", "proj": "matrix", "projBias": "eight", "relativePosition": "table"}),
            json!({"op": "constant", "value": "eight"}),
        ]
    }

    fn example_weights() -> Weights {
        let mut r = Values(11);
        let mut w = Weights::new();
        for (name, shape) in [
            ("conv", vec![8, 4, 3, 3]),
            ("up", vec![8, 4, 3, 3]),
            ("matrix", vec![8, 8]),
            ("qkv", vec![24, 8]),
            ("qkvBias", vec![24]),
            ("table", vec![49, 2]),
            ("eight", vec![8]),
            ("four", vec![4]),
        ] {
            let data = r.list(shape.iter().product());
            w.insert(name.into(), Weight { shape, data: Arc::new(data) });
        }
        w.insert("ones".into(), Weight { shape: vec![8], data: Arc::new(vec![1.0; 8]) });
        w
    }

    #[test]
    fn each_layer_type_can_be_read_and_run() {
        let w = example_weights();
        let mut r = Values(12);
        let x = r.tensor(Shape::new(1, 8, 12, 16));
        let mut seen: Vec<String> = Vec::new();
        for node in examples() {
            let op = node["op"].as_str().unwrap().to_string();
            let g = Graph::from_json(&json!({"inputChannels": 8, "nodes": [node]}), &w).unwrap();
            let plan = g.plan(x.shape()).unwrap();
            let y = run(&g, &x).unwrap();
            assert_eq!(y.shape(), plan.output(&g), "{op}");
            assert!(y.data().iter().all(|v| v.is_finite()), "{op}");
            assert_eq!(g.run_all(x.clone()).unwrap()[1], y, "{op}: a run in place gives the same result");
            seen.push(op);
        }
        for name in LAYER_TYPES {
            assert!(seen.iter().any(|s| s == name), "{name} has no example");
        }
    }

    #[test]
    fn layers_that_run_in_place_do_not_change_values_that_are_still_in_use() {
        let json = json!({
            "inputChannels": 1,
            "nodes": [
                {"name": "a", "op": "scale", "factor": 2.0},
                {"name": "b", "op": "relu", "inputs": ["a"]},
                {"name": "c", "op": "scale", "factor": -1.0, "inputs": ["a"]},
                {"name": "d", "op": "add", "inputs": ["b", "c"]},
                {"name": "unused", "op": "tanh", "inputs": ["d"]},
                {"name": "e", "op": "sub", "inputs": ["d", "input"]},
            ],
            "output": "e",
        });
        let g = Graph::from_json(&json, &Weights::new()).unwrap();
        let x = Tensor::from_nchw(Shape::new(1, 1, 1, 2), &[3.0, -4.0]).unwrap();
        // a = 6, -8; b = 6, 0; c = -6, 8; d = 0, 8; e = -3, 12.
        assert_eq!(run(&g, &x).unwrap().to_nchw(), [-3.0, 12.0]);
    }

    #[test]
    fn the_plan_counts_the_memory_that_is_in_use_at_the_same_time() {
        let w = weights(&[("k", &[4, 1, 3, 3], &[0.0; 36]), ("m", &[1, 4, 1, 1], &[0.0; 4])]);
        let json = json!({
            "inputChannels": 1,
            "nodes": [
                {"op": "conv2d", "weight": "k", "padding": 1},
                {"op": "relu"},
                {"op": "conv2d", "weight": "m"},
            ],
        });
        let g = Graph::from_json(&json, &w).unwrap();
        let plan = g.plan(Shape::new(1, 1, 10, 20)).unwrap();
        // First layer: the input (200 values), the padded copy (12 * 22) and the result (800).
        assert_eq!(plan.peak_bytes, 4 * (200 + 264 + 800));
        assert_eq!(plan.cost, 200 * 36 + 800 + 200 * 4);
        assert!(g.plan(Shape::new(1, 2, 10, 20)).is_err());
        assert!(g.plan(Shape::new(1, 1, 0, 20)).is_err());
        assert!(g.plan(Shape::new(1, 1, 1 << 40, 1 << 40)).is_err());
    }

    #[test]
    fn a_wrong_description_gives_an_error_that_names_the_layer() {
        let w = example_weights();
        let error = |nodes: Value| Graph::from_json(&json!({"inputChannels": 8, "nodes": nodes}), &w).unwrap_err();
        let e = error(json!([{"name": "memory", "op": "lstm"}]));
        assert!(e.contains("\"memory\" (lstm)") && e.contains("not supported") && e.contains("conv2d"), "{e}");
        for (nodes, part) in [
            (json!([]), "between 1 and"),
            (json!([{"name": "x"}]), "no `op`"),
            (json!([7]), "JSON object"),
            (json!([{"op": "conv2d"}]), "`weight` is missing"),
            (json!([{"op": "conv2d", "weight": "none"}]), "no tensor \"none\""),
            (json!([{"op": "conv2d", "weight": "eight"}]), "dimensions"),
            (json!([{"op": "conv2d", "weight": "conv", "bias": "four"}]), "8 bias values"),
            (json!([{"op": "conv2d", "weight": "conv", "stride": 0}]), "`stride`"),
            (json!([{"op": "conv2d", "weight": "conv", "dilation": 0}]), "`dilation`"),
            (json!([{"op": "conv2d", "weight": "conv", "groups": 1000000}]), "too many channels"),
            (json!([{"op": "conv2d", "weight": "conv", "padding": [1, 2, 3]}]), "`padding`"),
            (json!([{"op": "conv2d", "weight": "conv", "padding": -1}]), "`padding`"),
            (json!([{"op": "conv2d", "weight": "conv", "paddingMode": "mirror"}]), "replicate"),
            (json!([{"op": "relu", "slope": 1}]), "`slope` is not supported"),
            (json!([{"op": "relu", "inputs": ["later"]}, {"name": "later", "op": "relu"}]), "not an earlier layer"),
            (json!([{"op": "relu", "inputs": ["input", "input"]}]), "2 inputs"),
            (json!([{"op": "add"}]), "`inputs` is missing"),
            (json!([{"name": "a", "op": "relu"}, {"name": "a", "op": "relu"}]), "the name \"a\""),
            (json!([{"name": "input", "op": "relu"}]), "the name \"input\""),
            (json!([{"op": "resize"}]), "`scale` is missing"),
            (json!([{"op": "resize", "scale": 0}]), "`scale`"),
            (json!([{"op": "resize", "scale": 2, "mode": "lanczos"}]), "`mode`"),
            (json!([{"op": "pixelShuffle", "factor": 0}]), "`factor`"),
            (json!([{"op": "windowAttention", "window": 4, "heads": 3, "qkv": "qkv", "proj": "matrix"}]), "heads"),
            (json!([{"op": "batchNorm", "mean": "eight", "variance": "four"}]), "different sizes"),
            (json!([{"op": "avgPool", "kernel": 0}]), "`kernel`"),
            (json!([{"op": "scale", "factor": "two"}]), "`factor` must be a number"),
        ] {
            let e = error(nodes.clone());
            assert!(e.contains(part), "{nodes}: {e}");
        }
        assert!(Graph::from_json(&json!([]), &w).is_err());
        assert!(Graph::from_json(&json!({"nodes": [{"op": "relu"}]}), &w).is_err());
        let e = Graph::from_json(&json!({"inputChannels": 8, "nodes": [{"op": "relu"}], "output": "x"}), &w).unwrap_err();
        assert!(e.contains("\"x\""), "{e}");
    }

    #[test]
    fn shape_errors_are_found_before_the_run() {
        let w = example_weights();
        let plan = |nodes: Value, h: usize, width: usize| {
            Graph::from_json(&json!({"inputChannels": 8, "nodes": nodes}), &w).unwrap().plan(Shape::new(1, 8, h, width))
        };
        for (nodes, part) in [
            (json!([{"op": "sliceChannels", "count": 5}, {"op": "conv2d", "weight": "conv", "groups": 2}]), "needs 8 input channels"),
            (json!([{"op": "pixelUnshuffle", "factor": 5}]), "not a multiple of 5"),
            (json!([{"op": "sliceChannels", "count": 7}, {"op": "pixelShuffle", "factor": 2}]), "not a multiple of 4"),
            (json!([{"op": "prelu", "weight": "four"}]), "4 values for 8 channels"),
            (json!([{"name": "p", "op": "maxPool"}, {"op": "add", "inputs": ["p", "input"]}]), "do not match"),
            (json!([{"op": "groupNorm", "groups": 3}]), "3 groups"),
            (json!([{"op": "conv2d", "weight": "conv", "groups": 2, "dilation": 20}]), "larger than the padded input"),
        ] {
            let e = plan(nodes.clone(), 12, 16).unwrap_err();
            assert!(e.contains(part) && e.contains("Layer \"layer"), "{nodes}: {e}");
        }
    }

    #[test]
    fn a_cancelled_run_stops() {
        let g = Graph::from_json(&json!({"inputChannels": 1, "nodes": [{"op": "relu"}]}), &Weights::new()).unwrap();
        let control = Control::default();
        control.cancel();
        let x = Tensor::zeros(Shape::new(1, 1, 2, 2)).unwrap();
        assert_eq!(g.run(x, &control), Err(super::super::control::CANCELLED.to_string()));
    }
}
