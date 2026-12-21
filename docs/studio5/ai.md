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
- `output` of a selection command: `selection` (default), `layerMask`, `channel`.
- `output` of a fill command: `current` (default), `newLayer`, `duplicate`.
- `allLayers`: true reads the merged image, false reads the active layer.
- `colorAdaptation`: `none`, `default`, `high`. It removes the color step at the border of the fill.

### Selection

| Id | Parameters (range, default) | Result |
|---|---|---|
| `ai.selectObject` | `rect`, `lasso` or `points` (one is mandatory if there is no selection); a point can be `[x, y, false]` for the background; `radius` (0.5–500, 4); `mode`; `output`; `allLayers` (true) | `pixels`, `bounds`, `output`, `borderQuality` |
| `ai.refineObject` | `points` (mandatory); `add` (true); `radius` (0.5–500, 4); `mode`; `output` | same as above |
| `image.ai.autoSubject` | `candidate` (0–3, 0); `mode`; `output`; `allLayers` (true) | `has_selection`, `confidence`, `candidate`, `candidates` (list of `confidence`, `coverage`, `bounds`) |
| `ai.refineHair` | `radius` (1–100, 10); `output`; `allLayers` (true) | `pixels`, `bounds`, `softPixels` |
| `ai.selectSky` | `mode`; `output`; `allLayers` (true) | `pixels`, `bounds`, `borderQuality` |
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
| `ai.contentAwareScale` | `widthPct`, `heightPct` (1–400, 80 and 100), or `width`, `height` in pixels; `amount` (0–100, 100); `protectSkin` (false); `protectSelection` (true) | `width`, `height`, `x`, `y`, `protected` |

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
| `ai.palette` | `count` (1–16, 6) | `colors` (list of `hex`, `rgb`, `name`, `share`) |

## Methods

| Function | Method |
|---|---|
| Object selection | GrabCut: two mixtures of 5 Gaussians, an 8-neighbor contrast term, Boykov-Kolmogorov max-flow on SLIC superpixels, then on pixels in a band on each pyramid level |
| Subject | Boundary connectivity and contrast on superpixels, with weak cues from texture, focus, position and skin-like color; then a graph cut |
| Matting | Closed-form matting with conjugate gradients in the band; multi-level estimate of the object color |
| Fill | PatchMatch and weighted voting with 7 x 7 patches from coarse to fine; a Laplace membrane at the border |
| Content-aware scale | Seam carving with forward energy, with many separate seams in one pass |
| Noise | Median estimate in calm blocks; non-local means, or wavelet shrinkage |
| Blur | Richardson-Lucy with total variation on the luma, for a blur that the user describes |
| Haze, low light, tone | Dark channel prior; light map with a guided filter; exposure fusion |
| Color | Sliced optimal transport or Lab statistics; four estimators of the light color; k-means |
| Straighten | Groups of pixels with similar gradient direction, and one weighted line fit for each group |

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

@@CHECKS@@
