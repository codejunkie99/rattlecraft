# Studio v5: local image analysis (`ai`)

## Purpose

This area selects objects, removes them, fills areas, separates objects from the background, and
corrects noise, light and color. All methods are classical algorithms. They run on the local
computer. No neural network and no network connection is in use. The methods find differences in
color, texture and position. They do not know what an object is.

The code is in `rust-engine/src/studio5/ai/`.

## Commands

Coordinates are document pixels. `points` and `lasso` are lists such as `[[10, 20], [30, 40]]`.
`rect`, `sampleRect` and all results named `bounds` or `crop` are `[x, y, width, height]`.

These parameters have the same meaning in all commands that have them:

- `mode`: `replace` (default), `add`, `subtract`, `intersect`. It combines the result with the selection.
- `output` of a selection command: `selection` (default), `layerMask`, `channel`, `newLayer`.
  `newLayer` makes a copy of the active layer with the result as its mask, and hides the old layer.
- `softEdge` (0–100 pixels, 4): the width of the band at the border where closed-form matting finds
  the opacity. With 0, the mask keeps the border of the graph cut.
- `output` of a fill command: `current` (default), `newLayer`, `duplicate`.
- `allLayers`: true reads the merged image, false reads the active layer.
- `colorAdaptation`: `none`, `default`, `high`. It removes the color step at the border of the fill.

### Selection

| Id | Parameters (range, default) | Result |
|---|---|---|
| `ai.selectObject` | `rect`, `lasso` or `points` (one is mandatory if there is no selection); a point can be `[x, y, false]` for the background; `radius` (0.5–500, 4); `softEdge`; `mode`; `output`; `allLayers` (true) | `pixels`, `bounds`, `output`, `borderQuality` |
| `ai.refineObject` | `points` (mandatory); `add` (true); `radius` (0.5–500, 4); `softEdge`; `mode`; `output` | same as above. It starts from the last object. If the selection changed after that, it starts from the selection. |
| `image.ai.autoSubject` | `candidate` (0–3, 0); `softEdge`; `mode`; `output`; `allLayers` (true) | `has_selection`, `confidence`, `candidate`, `candidates` (list of `confidence`, `coverage`, `bounds`) |
| `ai.refineHair` | `radius` (1–100, 10); `output`; `allLayers` (true) | `pixels`, `bounds`, `softPixels` |
| `ai.selectSky` | `mode`; `output`; `allLayers` (true) | `pixels`, `bounds`, `borderQuality` |
| `ai.similarRegions` | needs a selection as the example; `tolerance` (0–100, 25); `output`; `allLayers` (true) | `pixels`, `bounds`, `output` |
| `ai.autoCrop` | `ratio` (`any`, `original`, `1:1`, `3:2`, `4:3`, `4:5`, `16:9`; `any`); `candidate` (0–3, 0) | `crop`, `score`, `suggestions`. The crop becomes the selection. Use `image.crop` after it. |

### Remove and fill

| Id | Parameters (range, default) | Result |
|---|---|---|
| `edit.contentAwareFill` | needs a selection; `sampling` (`auto`, `rectangular`, `custom`; `auto`); `margin` (0–4000, 200) for `rectangular`; `sampleRect` for `custom`; `colorAdaptation`; `rotation` (0–180, 0); `scale` (false); `mirror` (false); `output`; `allLayers` (false) | `pixels`, `bounds`, `output`, `layer`, `method` |
| `image.ai.generativeExpand` | `left`, `top`, `right`, `bottom` (0–8000, 0); `pad_pct` (1–100, 20) if all four are 0; `colorAdaptation`; `mirror` | `w`, `h`, the four sides, `layer` |
| `ai.removeStroke` | `points` (mandatory); `radius` (0.5–500, 12); `colorAdaptation`; `output`; `allLayers` (false) | as `edit.contentAwareFill` |
| `ai.removeObject` | needs a selection; `grow` (0–100, 4); `colorAdaptation`; `mirror`; `output`; `allLayers` (false) | as `edit.contentAwareFill` |
| `ai.fillTransparent` | `colorAdaptation`; `mirror` | as `edit.contentAwareFill`. The result is a new layer. |
| `ai.removeBackground` | uses the selection, or finds the subject; `radius` (0–100, 6); `decontaminate` (true) | `pixels`, `bounds`, `confidence`, `decontaminated` |
| `edit.contentAwareScale` | `widthPct`, `heightPct` (1–400, 80 and 100), or `width`, `height` in pixels; `amount` (0–100, 100); `protectSkin` (false); `protectSelection` (true) | `width`, `height`, `x`, `y`, `protected` |

`edit.contentAwareFill` also accepts the old parameters: `apply`, `mode`, `grain` (no effect),
`margin`, `colorAdapt` (0–100) and `newLayer`. `image.ai.generativeExpand` keeps all layers. It
adds one layer with the new border pixels.

### Corrections of the active layer

| Id | Parameters (range, default) | Result |
|---|---|---|
| `image.ai.denoise` | `strength` (0–100, 36); `method` (`nonLocalMeans`, `wavelet`); `color` (0–100, 50); `detail` (0–100, 10). 50 is the measured noise level. | `noiseLuminance`, `noiseColor`, `strength`, `method` |
| `ai.deblur` | `kind` (`gaussian`, `motion`); `radius` (0.3–10, 1.5); `length` (1–100, 10); `angle` (-180–180, 0); `rounds` (1–200, 20); `smooth` (0–100, 20) | `kind`, `rounds`, `detailBefore`, `detailAfter` |
| `ai.dehaze` | `strength` (0–100, 80) | `hazeColor` |
| `ai.lowLight` | `strength` (0–100, 70) | `meanBefore`, `meanAfter` |
| `ai.autoTone` | `strength` (0–100, 60) | `meanBefore`, `meanAfter` |
| `ai.autoWhiteBalance` | `method` (`combined`, `grayWorld`, `whitePatch`, `shadesOfGray`, `grayEdge`); `strength` (0–100, 100) | `light` (linear RGB with the mean 1) |
| `ai.colorTransfer` | `path` (mandatory); `method` (`optimalTransport`, `statistics`); `strength` (0–100, 100) | `reference` (size) |
| `ai.autoStraighten` | `limit` (1–30, 15); `corners` (`transparent`, `fill`) | `degrees`, `tilt`, `confidence`, `lines`, `crop`, `changed` |
| `ai.reduceJpegArtifacts` | `strength` (0–100, 50) | `strength`, `blockiness` |
| `ai.colorize` | `scribbles` (mandatory): a list of `color` (`#rrggbb`), `points` and an optional `radius`; `radius` (0.5–500, 4) for all others; `strength` (0–100, 100) | `scribbles` (count) |
| `ai.palette` | `count` (1–16, 6) | `colors` (list of `hex`, `rgb`, `name`, `share`) |

## Methods

| Function | Method |
|---|---|
| Object selection | GrabCut: two mixtures of 5 Gaussians, an 8-neighbor contrast term, Boykov-Kolmogorov max-flow on SLIC superpixels, then on pixels in a band on each pyramid level |
| Subject | Boundary connectivity and contrast on superpixels, with weak cues from texture, focus, position and skin-like color; then a graph cut |
| Matting | Closed-form matting with conjugate gradients in the band; multi-level estimate of the object color |
| Fill | PatchMatch and weighted voting with 7 x 7 patches from coarse to fine; a Laplace membrane at the border |
| Content-aware scale | Seam carving with forward energy and an energy for the details in the neighborhood, with many separate seams in one pass |
| Noise | Median estimate in calm blocks; non-local means, or wavelet shrinkage |
| Blur | Accelerated Richardson-Lucy (Biggs and Andrews) with total variation on the luma, for a blur that the user describes |
| Haze, low light, tone | Dark channel prior; light map with a guided filter; exposure fusion |
| Color | Sliced optimal transport or Lab statistics; four estimators of the light color; k-means |
| Similar regions | A mixture of Gaussians from the example, compared with all superpixels |
| Colorize | Weighted least squares on the lightness (after Levin and others), solved from a small image to the full image |
| JPEG blocks | Hard limit on the coefficients of an 8 x 8 cosine transform at 16 shifted positions |
| Straighten | Groups of pixels with similar gradient direction, and one weighted line fit for each group |

## In the window

- The tool Object Selection sends a box or a press to `ai.selectObject`. "Output to" in the options
  bar selects the selection, a layer mask or a new layer with a mask.
- "Correct with strokes" sends strokes to `ai.refineObject`. The button Subtract of the options bar
  removes a part. The user interface framework does not give the Shift and Alt keys for a drag.
- "Remove tool" in the options of the Spot Healing Brush sends a stroke to `ai.removeStroke`.
- Filter > Local AI > Colorize opens a window for `ai.colorize`. A press on the picture sets a color hint.
- The AI panel shows all functions. For a function without its neural model, the panel gives the
  task of the model and a button that opens the file dialog.

## Session state

`session.v5.ai` has these public fields:

- `object: Option<Arc<Object>>`: the last selected object. `ai.refineObject` starts from it.
- `candidates: Arc<Vec<Candidate>>`: the result of the last `image.ai.autoSubject`.
- `progress: Progress`: clone it before you start a command on a worker thread. `fraction()` gives
  0 to 1, `is_running()` tells if a command runs, and `cancel()` stops the command. A stopped
  command returns the error `Cancelled` and does not change the document.

Functions for an interactive user interface:

- `ai::segment::ImageModel::new(surface)`, `Object::select(model, hints)`, `Object::correct(hint)`, `Object::mask()`.
- `ai::subject::find(&model, count, &progress.whole())` for the candidates.
- `ai::fill::fill_near(image, hole, source, reach, options, step)` for other tools that must fill pixels, for example after a crop or a rotation.
- `ai::matting::refine(image, mask, radius, step)` and `ai::matting::foreground(image, alpha)`.

An undo step restores `object` and `candidates` when the project area calls `restore_from`. The
progress handle stays.

## File formats

This area writes no files. `ai.colorTransfer` reads an image file through `session.io`.

## Checks

The tests use images with a known truth. Each module has its tests in its own file.

State on 2026-12-21:

| Group | Tests | State |
|---|---|---|
| All algorithm files (all files of this area except `commands.rs`) | 63 | All passed after the last change, in a separate test program that contains only these files |
| Commands (`commands.rs`) | 18 | Not run after the last change of the algorithms |
| Window: object tool, remove tool, Colorize, AI panel | 9 | Not run after the last change of the algorithms |

The complete test suite of the engine was not run after the last change of this area.

The confidence of a subject got one more factor on 2026-12-21: how clearly its colors differ from
the other parts. The confidence values for pictures on this page include this factor.

These values come from a separate test program:

| Check | Result |
|---|---|
| Object from a rectangle with noise (standard deviation 6), 1920 x 1080 | Intersection over union 0.9995 without a correction |
| Other start: rectangle, added part, removed part | 0.9990, 0.9989, 0.9969 |
| Largest opacity error at a soft edge | 0.005 (limit in the test: 0.03) |
| Subject on a synthetic image, 1920 x 1080 | Intersection over union 0.9997, confidence 0.958 |

Object selection and Select Subject were also used on `examples/sierra_dusk.png` and on
photographs, and the pictures were examined. The sun disc of `sierra_dusk.png` was found with a
confidence of 0.92. No picture of a fill, an expansion, a noise reduction or a tone correction was
examined. No result was compared with a different program.

## Performance

Best of 7 runs in a release build, on a computer that also ran other work:

| Step | 1920 x 1080 | 3840 x 2160 |
|---|---|---|
| Image model (one time for each image) | 55–71 ms | 99 ms |
| First selection | 77 ms | 231 ms |
| Correction | 23 ms | 115 ms |
| Saliency map | 320 ms | not measured |
| Subject candidates | 386 ms | not measured |

The first selection was measured before the search with three starts was added. The candidates
were measured before the central candidate was added. The times of all other functions were not
measured.

## Limits

- The methods do not know objects. A person with clothes in the colors of the background can lose
  these parts in a selection from a rectangle. Correct the selection with `ai.refineObject`.
- Select Subject gives a low confidence for images without a clear contrast, for example 0.15 for a
  group of apples. Examine the candidates in that case. A picture of only a sky gave no candidate.
- A fill copies only opaque pixels. The sampling area must have an opaque area of 7 x 7 pixels, if
  not, the command gives an error and changes nothing. For Content-Aware Expand, this is the
  complete image, so a document with only half transparent pixels cannot be expanded in this way.
- `ai.selectSky` uses rules. It can take water, snow or a white wall for sky. There is no command
  that replaces the sky.
- `ai.deblur` reverses only the blur that the user describes. It does not find the blur.
- `ai.reduceJpegArtifacts` measures the blocks on the 8 x 8 grid that starts at the top left pixel.
  It does not search for the grid of a cropped image.
- `image.ai.generativeExpand` continues textures and structures of the image. It does not make new
  objects. The limits are 16384 pixels for each side and 100 megapixels.
- `grain` of `edit.contentAwareFill` has no effect. It stays so that old scripts work.
- An undo step of the base stores the document and the text layers. After
  `image.ai.generativeExpand`, an undo does not restore the size of channels, vector masks and paths.
- These functions are not available: BM3D, Wiener filter, automatic search for the blur, sky
  replacement, style transfer, detection of duplicate regions, automatic width for `ai.refineHair`.
