# Neural networks

## Purpose

This area runs neural networks on the CPU of the computer. It sends no data to a network service.
It has a runtime for networks, a file format for models, one trained model for super resolution,
and commands that use the models.

## Commands

| Id | Parameters (range, default) | Result |
|---|---|---|
| `image.ai.superRes2x` | `target`: `document` or `layer` (`document`); `model`: id (empty: automatic) | `w`, `h`, `target`, `layers`, `layerWidth`, `layerHeight`, `model`, `method` (`network` or `bicubic`) |
| `neural.superRes4x` | The same parameters | The same result. A 2x model runs two times |
| `neural.denoise` | `strength`: 0 to 200 percent (100); `detail`: 0 to 100 percent (0); `noise`: 0 to 75 (0: measure); `model` | `model`, `noise`, `measured`, `changedPixels`, `w`, `h` |
| `neural.jpegCleanup` | `strength`: 0 to 100 percent (100); `model` | `model`, `changedPixels`, `w`, `h` |
| `neural.segment` | `output`: `selection` or `layerMask` (`selection`); `threshold`: 0 to 100 percent (0: soft edges); `model` | `model`, `output`, `selectedPixels` |
| `neural.runModel` | `model` (necessary); `strength`: 0 to 100 percent (100); `noise`: 0 to 75 (0: measure) | `model`, `changedPixels`, `w`, `h` |
| `neural.loadModel` | `path` (necessary): an `.rcmodel` file | The description of the model, `replaced`, `loadedModels` |
| `neural.listModels` | None | `count`, `builtIn`, `models` |
| `neural.removeModel` | `model` (necessary) | `removed`, `loadedModels` |

The program has one model: `rattlecraft-superres2x`. The commands `neural.denoise`,
`neural.jpegCleanup` and `neural.segment` need a model that the user loads. Without a model, they
return an error that says this. The id `bicubic2x` selects the classical bicubic method.

Rules for the pixels:

- The network gets only the colors. The alpha channel keeps its values, or it gets a bicubic
  enlargement. Transparent pixels get the color of a visible pixel near them before the run.
- A command for the active layer obeys the locks and the selection, and makes one undo step.
- `target: layer` enlarges only the active layer. The top left corner stays at its position. The
  selection has no effect, because the size changes.
- `target: document` enlarges all pixel layers, masks, the selection, guides, layer offsets, shape
  data, layer effects, text data, vector masks, alpha channels, paths, slices, the transforms of
  smart objects, timeline offsets and the layer styles. Text layers are drawn again at the new size
  if their pixels are the pixels of the text engine.

## Session state

- `session.v5.neural.models`: the loaded models. `State::all()` gives all models.
- `session.v5.neural.control`: an `Arc<Control>`. Copy the `Arc` before a command starts. Then
  another thread can call `progress()` (0 to 1) and `cancel()`.
- Undo and a new document do not change the models. The project file does not contain them.

## File formats

A model package (`.rcmodel`) is a ZIP archive with `model.json` and `weights.safetensors`.

`model.json` has these entries: `format` (`rcmodel`), `version` (1), `id`, `name`, `task`
(`superResolution`, `denoise`, `jpegCleanup`, `segmentation`, `restore`), `scale` (1 to 8), `input`
(`channels`: `rgb`; `noiseLevel`: true or false; `range`: the values for black and white;
`colorSpace`: `srgb` or `linear`), `output` (`image`, `residual`, `mask`), `overlap` (only for a
network that reads the complete image), `description`, `author`, `license`, `weights` (`file` and
`sha256`) and `graph`.

`graph` has `inputChannels`, `nodes` and `output`. Each node has `op`, and it can have `name`,
`inputs` and attributes. The default input is the node before it. `input` is the network input.
Types: `conv2d`, `convTranspose2d`, `linear`, `relu`, `leakyRelu`, `prelu`, `gelu`, `sigmoid`,
`silu`, `tanh`, `clip`, `scale`, `softmax`, `add`, `sub`, `mul`, `concat`, `sliceChannels`,
`flatten`, `pixelShuffle`, `pixelUnshuffle`, `batchNorm`, `layerNorm`, `groupNorm`, `maxPool`,
`avgPool`, `globalAvgPool`, `globalMaxPool`, `resize`, `pad`, `windowAttention`, `constant`.

The `safetensors` reader accepts F32, F16, BF16 and I8. It refuses gaps, wrong sizes, two equal
names and a header of more than 16 MB. An I8 tensor can have factors in the tensor `<name>.scale`.

The loader checks the checksum, all values, all shapes, the channels and the scale before it accepts
a model. An unknown layer type or attribute is an error with the name of the layer.

## The trained model

`rust-engine/assets/models/superres2x.rcmodel` has 24,228 weights (46,400 bytes, 16-bit values). It
adds the result of six 3x3 convolutions to a bicubic enlargement. `tools/train_models` has the
training program (Rust, with its own gradients and Adam) and `pack.py`.

The training data was only drawings that the program makes (shapes, textures, landscapes, screens,
text in the bundled fonts) and the columns 0 to 479 of `examples/sierra_dusk.png`. The training ran
for 5.2 minutes (751 steps with 12 image parts each): 0.5 minutes with two threads and then on one
processor core, at low priority. It stopped before its planned end of 12.5 minutes, so a longer
training can give a better model.

To train again, use these commands:

```
cargo build --release --manifest-path tools/train_models/Cargo.toml
train-models train superres 30 2 <folder>
train-models evaluate superres <folder>
python3 tools/train_models/pack.py <folder> rust-engine/assets/models/superres2x.rcmodel \
    rattlecraft-superres2x "Super Resolution 2x" superResolution 2 "<description>"
```

After a new training, change the PSNR value in the test `the_built_in_network_has_the_documented_quality`.

PSNR in dB / SSIM on images that are not in the training data, without a border of 4 pixels:

| Test (method that made the small image) | Network | Bicubic | Lanczos | Unsharp (old command) |
|---|---|---|---|---|
| Example image, columns 496 to 959 (bicubic) | **42.59 / 0.9951** | 41.47 / 0.9938 | 41.66 / 0.9939 | 40.67 / 0.9912 |
| Example image, columns 496 to 959 (2x2 mean) | **42.57 / 0.9949** | 41.77 / 0.9943 | 41.83 / 0.9940 | 40.51 / 0.9913 |
| 12 new drawings, mean (bicubic) | **36.28 / 0.9510** | 34.73 / 0.9292 | 35.46 / 0.9374 | 32.68 / 0.9160 |
| 12 new drawings, mean (2x2 mean) | **36.11 / 0.9491** | 34.89 / 0.9339 | 35.60 / 0.9402 | 32.65 / 0.9184 |

The network is better than all other methods in 24 of the 26 tests. In the other two tests (one
almost flat drawing) all methods except unsharp have more than 56 dB, and the network is 0.3 dB and
0.1 dB below bicubic.

The training program made these numbers with 32-bit weights. The example image is a computer
drawing and not a photo. There is no test with a real photo.

## Checks

These checks ran:

- 39 engine tests of the runtime: 300 random convolutions, 300 random transposed convolutions and 200
  random pools against a slow reference, each layer type, 27 wrong graphs, and 250 random networks.
  For these networks the result in tiles has the same bits as the result for the complete image.
- 4 tests of the training program: the gradients of all layers that it uses agree with central
  differences, and Adam finds a known minimum.

The model files, the image pipeline, the commands and their tests were written after the last build.
They did not have a compiler or test run when this page was written. `pack.py` makes the package with
Python, NumPy and `zipfile`, so the engine test that loads it also checks the readers independently.

## Performance

The time for an image of 1920x1080 pixels is not measured. The super resolution model needs
approximately 24,000 multiplications for each input pixel. One convolution (32 channels, 3x3) made
8 to 10.5 billion multiplications each second on one thread of the 2.3 GHz test computer, with other
programs active.

## Limits

- The model for super resolution is small. It makes edges sharper, but it does not invent detail.
  It knows images that were made smaller by two. Noise and JPEG blocks also become sharper.
- The quality of `neural.superRes4x` is not measured. It runs the 2x model two times, and the second
  run gets an image that the training did not contain. `model: bicubic2x` gives the classical result.
- At the base version, undo restores only the document and the text data. After `target: document`, the
  other data beside the document (for example paths and alpha channels) stays large until the history
  also saves it.
- There is no trained model for denoise, for JPEG cleanup or for segmentation. A denoise training
  stopped after about 100 steps, and its result was not useful. Segmentation needs a large model.
- There is no ONNX importer. The input of a model must be RGB: models for one luma channel do not run.
- The commands work with 8-bit pixels. `target: document` returns an error for a document with 16-bit
  or 32-bit layers. It removes the old HDR buffers (`hdr_buffers`).
- The size values of the base layer effects have 8 bits, so they stop at 255.
- The largest result has 16384 pixels on each side.
