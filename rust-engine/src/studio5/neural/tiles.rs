//! Runs a network on a large image in parts.
//!
//! Each tile has a core and an overlap. The network runs on the tile, and only the result of
//! the core is kept. [`Graph::reach`] gives the overlap that makes the result equal to a run on
//! the complete image: all input pixels that have an effect on the core are in the tile, and
//! the layers pad the image only at its real edges.

use super::control::Control;
use super::graph::{Graph, Plan, Reach};
use super::layers::Ratio;
use super::tensor::{Shape, Tensor};

/// The default limit for the tensors of one run.
pub const DEFAULT_MEMORY: usize = 768 << 20;

/// The smallest core of a tile. A smaller core would only compute overlap.
const MIN_CORE: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileOptions {
    /// The limit for the tensors of the network in bytes. The input and output images are not
    /// part of this limit.
    pub max_bytes: usize,
    /// The size of the core in input pixels. `None` selects the size with the smallest cost
    /// that is within the memory limit.
    pub tile: Option<usize>,
    /// The overlap for a network that reads the complete image. The result then depends on the
    /// tiles. `None` runs such a network only on the complete image.
    pub approximate_overlap: Option<usize>,
}

impl Default for TileOptions {
    fn default() -> Self {
        Self { max_bytes: DEFAULT_MEMORY, tile: None, approximate_overlap: None }
    }
}

/// One axis of a tile. All values are pixels: `input` in the input image, `keep` in the result of
/// the tile, and `output` in the complete result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    input: (usize, usize),
    keep: (usize, usize),
    output: usize,
}

/// The division of one image.
#[derive(Clone, Debug, PartialEq)]
pub struct Tiling {
    rows: Vec<Span>,
    columns: Vec<Span>,
    pub output: Shape,
    /// The largest quantity of memory for the tensors of the network at one time.
    pub peak_bytes: usize,
    /// The approximate number of multiplications for all tiles.
    pub cost: u64,
}

impl Tiling {
    pub fn count(&self) -> usize {
        self.rows.len() * self.columns.len()
    }
}

/// A rectangle in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub y: usize,
    pub x: usize,
    pub h: usize,
    pub w: usize,
}

fn split(size: usize, core: usize, before: usize, after: usize, multiple: usize, scale: Ratio, output: usize) -> Result<Vec<Span>, String> {
    let to_output = |v: usize| scale.apply(v).ok_or("The image is too large");
    let mut spans = Vec::new();
    let mut a = 0;
    while a < size {
        // A small rest becomes part of the last tile.
        let b = if size - a < core + core / 4 { size } else { a + core };
        let start = a.saturating_sub(before) / multiple * multiple;
        let end = if b == size { size } else { (b + after).next_multiple_of(multiple).min(size) };
        let first = to_output(start)?;
        let (keep_start, keep_end) = (to_output(a)?, if b == size { output } else { to_output(b)?.min(output) });
        // A network without padding gives a smaller result, so the last tiles can have no core.
        if keep_start < keep_end {
            spans.push(Span { input: (start, end), keep: (keep_start - first, keep_end - first), output: keep_start });
        }
        a = b;
    }
    if spans.last().is_none_or(|s| s.output + s.keep.1 - s.keep.0 != output) {
        return Err("The network changes the image size in a way that tiles do not permit".into());
    }
    Ok(spans)
}

impl Graph {
    /// Selects the tiles for an image with `h` rows and `w` columns.
    pub fn tiling(&self, h: usize, w: usize, options: &TileOptions) -> Result<Tiling, String> {
        let full = self.plan(Shape::new(1, self.input_channels, h, w))?;
        let output = full.output(self);
        let whole = |size: usize, out: usize| vec![Span { input: (0, size), keep: (0, out), output: 0 }];
        let complete = || Tiling { rows: whole(h, output.h), columns: whole(w, output.w), output, peak_bytes: full.peak_bytes, cost: full.cost };
        if options.tile.is_none() && full.peak_bytes <= options.max_bytes {
            return Ok(complete());
        }
        let approximate = |overlap| self.multiple().map(|multiple| Reach { before: [overlap; 2], after: [overlap; 2], multiple });
        let reach = match (self.reach(), options.approximate_overlap) {
            (Some(r), _) => Some(r),
            (None, Some(overlap)) => Some(approximate(overlap)?),
            (None, None) => None,
        };
        let Some(reach) = reach else {
            if full.peak_bytes <= options.max_bytes {
                return Ok(complete());
            }
            return Err(format!(
                "The network reads the complete image at one time. This image needs {} MB of memory, and the limit is {} MB",
                full.peak_bytes >> 20,
                options.max_bytes >> 20
            ));
        };
        let [my, mx] = reach.multiple;
        let sizes = |size: usize, multiple: usize| -> Vec<usize> {
            match options.tile {
                Some(t) => vec![t.max(1).next_multiple_of(multiple)],
                None => {
                    let mut v = vec![size.next_multiple_of(multiple)];
                    let mut t = 4096;
                    while t >= MIN_CORE {
                        v.push(t.next_multiple_of(multiple));
                        t = t * 3 / 4;
                    }
                    v.retain(|&c| c <= size.next_multiple_of(multiple));
                    v
                }
            }
        };
        let mut best: Option<Tiling> = None;
        let mut smallest = usize::MAX;
        for core_h in sizes(h, my) {
            for core_w in sizes(w, mx) {
                let tiling = self.divide(h, w, core_h, core_w, &reach, output)?;
                smallest = smallest.min(tiling.peak_bytes);
                if tiling.peak_bytes <= options.max_bytes && best.as_ref().is_none_or(|b| tiling.cost < b.cost) {
                    best = Some(tiling);
                }
            }
        }
        best.ok_or_else(|| {
            format!(
                "The network needs {} MB of memory for the smallest tile, and the limit is {} MB",
                smallest.div_ceil(1 << 20),
                options.max_bytes >> 20
            )
        })
    }

    fn divide(&self, h: usize, w: usize, core_h: usize, core_w: usize, reach: &Reach, output: Shape) -> Result<Tiling, String> {
        let [sy, sx] = self.scale();
        let rows = split(h, core_h, reach.before[0], reach.after[0], reach.multiple[0], sy, output.h)?;
        let columns = split(w, core_w, reach.before[1], reach.after[1], reach.multiple[1], sx, output.w)?;
        let mut plans: Vec<(Shape, Plan)> = Vec::new();
        let (mut peak_bytes, mut cost) = (0, 0u64);
        for r in &rows {
            for c in &columns {
                let shape = Shape::new(1, self.input_channels, r.input.1 - r.input.0, c.input.1 - c.input.0);
                // Most tiles have the same size.
                let known = plans.iter().position(|(s, _)| *s == shape);
                let i = match known {
                    Some(i) => i,
                    None => {
                        plans.push((shape, self.plan(shape)?));
                        plans.len() - 1
                    }
                };
                peak_bytes = peak_bytes.max(plans[i].1.peak_bytes);
                cost = cost.saturating_add(plans[i].1.cost);
            }
        }
        Ok(Tiling { rows, columns, output, peak_bytes, cost })
    }

    /// Runs the network on all tiles. `read` makes the input for a rectangle of the input image.
    /// `write` gets the finished part of the result and its place in the output image.
    pub fn run_tiles(
        &self,
        tiling: &Tiling,
        control: &Control,
        mut read: impl FnMut(Rect) -> Result<Tensor, String>,
        mut write: impl FnMut(Rect, &Tensor) -> Result<(), String>,
    ) -> Result<(), String> {
        for r in &tiling.rows {
            for c in &tiling.columns {
                control.check()?;
                let place = Rect { y: r.input.0, x: c.input.0, h: r.input.1 - r.input.0, w: c.input.1 - c.input.0 };
                let result = self.run(read(place)?, control)?;
                let (h, w) = (r.keep.1 - r.keep.0, c.keep.1 - c.keep.0);
                let kept = if (h, w) == (result.shape().h, result.shape().w) { result } else { result.crop(r.keep.0, c.keep.0, h, w)? };
                write(Rect { y: r.output, x: c.output, h, w }, &kept)?;
            }
        }
        Ok(())
    }

    /// Runs the network on a tensor, in tiles if the memory limit makes them necessary.
    pub fn run_image(&self, input: &Tensor, options: &TileOptions, control: &Control) -> Result<Tensor, String> {
        let s = input.shape();
        if s.n != 1 {
            return Err("A run in tiles needs a batch of one image".into());
        }
        let tiling = self.tiling(s.h, s.w, options)?;
        control.start(tiling.cost);
        let mut out = Tensor::zeros(tiling.output)?;
        self.run_tiles(
            &tiling,
            control,
            |r| input.crop(r.y, r.x, r.h, r.w),
            |r, t| {
                for y in 0..r.h {
                    for c in 0..t.shape().c {
                        out.row_mut(0, c, r.y + y)[r.x..r.x + r.w].copy_from_slice(t.row(0, c, y));
                    }
                }
                Ok(())
            },
        )?;
        control.finish();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::control::CANCELLED;
    use super::super::graph::{Weight, Weights};
    use super::super::reference::Values;
    use super::*;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// Builds random networks from layers that have a limited reach.
    struct Builder {
        r: Values,
        weights: Weights,
        nodes: Vec<Value>,
        channels: usize,
    }

    impl Builder {
        fn new(seed: u64, channels: usize) -> Self {
            Self { r: Values(seed), weights: Weights::new(), nodes: Vec::new(), channels }
        }

        fn weight(&mut self, shape: &[usize]) -> String {
            let name = format!("w{}", self.weights.len());
            let data = self.r.list(shape.iter().product());
            self.weights.insert(name.clone(), Weight { shape: shape.to_vec(), data: Arc::new(data) });
            name
        }

        fn conv(&mut self, kernel: usize, stride: usize, dilation: usize, padding: Value, mode: &str) {
            let out = self.r.range(2, 5);
            let (weight, bias) = (self.weight(&[out, self.channels, kernel, kernel]), self.weight(&[out]));
            self.nodes.push(json!({"op": "conv2d", "weight": weight, "bias": bias, "stride": stride, "dilation": dilation,
                "padding": padding, "paddingMode": mode}));
            self.channels = out;
        }

        fn layer(&mut self) {
            match self.r.range(0, 13) {
                0..=2 => {
                    let (k, d) = (self.r.range(1, 5), self.r.range(1, 2));
                    let mode = ["zeros", "replicate", "reflect"][self.r.range(0, 2)];
                    self.conv(k, 1, d, json!("same"), mode);
                }
                3 => {
                    let k = self.r.range(1, 3);
                    self.conv(k, 1, 1, json!(0), "zeros");
                }
                4 => {
                    let (k, p) = [(2, json!(0)), (3, json!(1)), (4, json!(1))][self.r.range(0, 2)].clone();
                    self.conv(k, 2, 1, p, "zeros");
                }
                5 => {
                    let slope = self.weight(&[1]);
                    self.nodes.push(json!({"op": "prelu", "weight": slope}));
                }
                6 => self.nodes.push(json!({"op": "layerNorm"})),
                7 => self.nodes.push(
                    [json!({"op": "maxPool", "kernel": 2}), json!({"op": "avgPool", "kernel": 3, "stride": 1, "padding": 1})][self.r.range(0, 1)]
                        .clone(),
                ),
                8 => {
                    let mode = ["nearest", "bilinear", "bicubic"][self.r.range(0, 2)];
                    let scale = [2.0, 1.5, 0.5, 3.0][self.r.range(0, 3)];
                    self.nodes.push(json!({"op": "resize", "mode": mode, "scale": scale}));
                }
                9 => {
                    let out = self.r.range(2, 4);
                    let (k, s, p) = [(2, 2, 0), (4, 2, 1), (3, 1, 1), (5, 3, 1)][self.r.range(0, 3)];
                    let weight = self.weight(&[self.channels, out, k, k]);
                    self.nodes.push(json!({"op": "convTranspose2d", "weight": weight, "stride": s, "padding": p}));
                    self.channels = out;
                }
                10 => {
                    let c = self.channels;
                    let (qkv, proj) = (self.weight(&[3 * c, c]), self.weight(&[c, c]));
                    let window = self.r.range(2, 4);
                    let shift = self.r.range(0, window - 1);
                    self.nodes.push(json!({"op": "windowAttention", "window": window, "shift": shift, "qkv": qkv, "proj": proj}));
                }
                11 => {
                    let mode = ["zeros", "replicate", "reflect"][self.r.range(0, 2)];
                    let p: Vec<usize> = (0..4).map(|_| self.r.range(0, 2)).collect();
                    self.nodes.push(json!({"op": "pad", "padding": p, "mode": mode}));
                }
                12 => {
                    let weight = self.weight(&[self.channels, 1, 3, 3]);
                    self.nodes.push(json!({"op": "conv2d", "weight": weight, "groups": self.channels, "padding": 1}));
                }
                _ => {
                    // Fewer rows and columns, and then the original size again with a skip layer.
                    let c = self.channels;
                    let start = self.nodes.last().map_or("input".to_string(), |_| format!("layer{}", self.nodes.len() - 1));
                    self.nodes.push(json!({"op": "pixelUnshuffle", "factor": 2}));
                    self.channels = 4 * c;
                    let weight = self.weight(&[4 * c, 4 * c, 3, 3]);
                    self.nodes.push(json!({"op": "conv2d", "weight": weight, "padding": 1}));
                    self.nodes.push(json!({"op": "pixelShuffle", "factor": 2}));
                    self.nodes.push(json!({"op": "add", "inputs": [format!("layer{}", self.nodes.len() - 1), start]}));
                    self.channels = c;
                }
            }
        }

        fn graph(&self, input: usize) -> Graph {
            Graph::from_json(&json!({"inputChannels": input, "nodes": self.nodes}), &self.weights).unwrap()
        }
    }

    #[test]
    fn a_run_in_tiles_gives_the_same_bits_as_a_run_on_the_complete_image() {
        let (mut tested, mut tiles, mut seed) = (0, 0, 0);
        while tested < 250 {
            seed += 1;
            let mut b = Builder::new(seed, 2);
            for _ in 0..b.r.range(1, 5) {
                b.layer();
            }
            let g = b.graph(2);
            let reach = g.reach().unwrap();
            let [my, mx] = reach.multiple;
            if my > 24 || mx > 24 {
                continue;
            }
            let (h, w) = (b.r.range(20, 70).next_multiple_of(my), b.r.range(20, 70).next_multiple_of(mx));
            let x = b.r.tensor(Shape::new(1, 2, h, w));
            if g.plan(x.shape()).is_err() {
                continue;
            }
            let full = g.run(x.clone(), &Control::default()).unwrap();
            for tile in [b.r.range(8, 20), b.r.range(20, 40)] {
                let options = TileOptions { tile: Some(tile), ..TileOptions::default() };
                // A valid convolution can make the result too small for this tile size.
                let Ok(tiling) = g.tiling(h, w, &options) else { continue };
                let result = g.run_image(&x, &options, &Control::default()).unwrap();
                assert_eq!(result.shape(), full.shape());
                assert!(result.data() == full.data(), "seed {seed}, tile {tile}, {w}x{h}, {reach:?}: {:?}", b.nodes);
                tiles += tiling.count();
            }
            tested += 1;
        }
        assert!(tiles > 2000, "only {tiles} tiles");
    }

    fn residual_network(channels: usize) -> Graph {
        let mut b = Builder::new(99, 1);
        for out in [channels, channels, 1] {
            let (weight, bias) = (b.weight(&[out, b.channels, 3, 3]), b.weight(&[out]));
            b.nodes.push(json!({"op": "conv2d", "weight": weight, "bias": bias, "padding": 1}));
            b.nodes.push(json!({"op": "relu"}));
            b.channels = out;
        }
        b.graph(1)
    }

    #[test]
    fn the_memory_limit_selects_the_tiles() {
        let g = residual_network(8);
        assert_eq!(g.reach(), Some(Reach { before: [3, 3], after: [3, 3], multiple: [1, 1] }));
        let full = g.plan(Shape::new(1, 1, 200, 300)).unwrap();
        let options = |max_bytes| TileOptions { max_bytes, ..TileOptions::default() };
        let one = g.tiling(200, 300, &options(full.peak_bytes)).unwrap();
        assert_eq!((one.count(), one.peak_bytes, one.cost), (1, full.peak_bytes, full.cost));
        let mut last_cost = full.cost;
        for part in [2, 5, 20] {
            let max = full.peak_bytes / part;
            let t = g.tiling(200, 300, &options(max)).unwrap();
            assert!(t.count() >= part && t.peak_bytes <= max, "{part}: {} tiles, {} bytes", t.count(), t.peak_bytes);
            assert!(t.cost >= last_cost, "smaller tiles have more overlap");
            last_cost = t.cost;
        }
        let e = g.tiling(200, 300, &options(1000)).unwrap_err();
        assert!(e.contains("smallest tile"), "{e}");
        let mut r = Values(3);
        let x = r.tensor(Shape::new(1, 1, 200, 300));
        let small = g.run_image(&x, &options(full.peak_bytes / 20), &Control::default()).unwrap();
        assert_eq!(small, g.run(x, &Control::default()).unwrap());
    }

    #[test]
    fn a_network_that_reads_the_complete_image_runs_in_tiles_only_on_request() {
        let json = json!({"inputChannels": 1, "nodes": [
            {"name": "mean", "op": "globalAvgPool"},
            {"op": "sub", "inputs": ["input", "mean"]},
        ]});
        let g = Graph::from_json(&json, &Weights::new()).unwrap();
        assert_eq!(g.reach(), None);
        let x = Values(4).tensor(Shape::new(1, 1, 64, 64));
        let e = g.run_image(&x, &TileOptions { max_bytes: 5000, ..TileOptions::default() }, &Control::default()).unwrap_err();
        assert!(e.contains("complete image"), "{e}");
        let options = TileOptions { max_bytes: 40_000, tile: Some(32), approximate_overlap: Some(8) };
        assert_eq!(g.tiling(64, 64, &options).unwrap().count(), 4);
        assert_eq!(g.run_image(&x, &options, &Control::default()).unwrap().shape(), x.shape());
        let circular = json!({"inputChannels": 1, "nodes": [{"op": "pad", "padding": 1, "mode": "circular"}]});
        assert_eq!(Graph::from_json(&circular, &Weights::new()).unwrap().reach(), None);
    }

    #[test]
    fn progress_increases_and_cancel_stops_between_tiles() {
        let g = residual_network(4);
        let options = TileOptions { tile: Some(32), ..TileOptions::default() };
        let tiling = g.tiling(64, 96, &options).unwrap();
        assert_eq!(tiling.count(), 6);
        let control = Control::default();
        control.start(tiling.cost);
        let mut seen = Vec::new();
        g.run_tiles(
            &tiling,
            &control,
            |r| Tensor::zeros(Shape::new(1, 1, r.h, r.w)),
            |_, _| {
                seen.push(control.progress());
                Ok(())
            },
        )
        .unwrap();
        assert!(seen.windows(2).all(|p| p[0] < p[1]) && *seen.last().unwrap() == 1.0, "{seen:?}");
        let mut count = 0;
        control.start(tiling.cost);
        let result = g.run_tiles(
            &tiling,
            &control,
            |r| Tensor::zeros(Shape::new(1, 1, r.h, r.w)),
            |_, _| {
                count += 1;
                if count == 2 {
                    control.cancel();
                }
                Ok(())
            },
        );
        assert_eq!((result, count), (Err(CANCELLED.to_string()), 2));
    }
}
