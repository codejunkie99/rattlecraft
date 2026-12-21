# Retouch tools

## Purpose

This area has the retouch tools: clone, heal, patch, tone, focus, erase, fill, gradient and paint mix. It also has commands for portrait and scan work. The code is in `rust-engine/src/studio5/retouch/`.

Each brush tool has two forms. The command `retouch.<tool>` runs one stroke with all its points. The object `Stroke` runs the same stroke step by step for the user interface. Both forms use the same code.

## Commands

### Common parameters

- `points`: a list of `[x, y]`, `[x, y, pressure]` or `{x, y, pressure}` in document pixels. A single point can be `x` and `y`.
- Brush: `size` 1 to 5000 px, `hardness` 0 to 100 %, `spacing` 1 to 1000 % of the size, `flow` 1 to 100 % (100), `pressureControls` `none`, `size` (default), `flow` or `sizeAndFlow`. The table gives the default of size, hardness and spacing as three numbers.
- Paint: `mode` (33 blend modes, `normal`) and `opacity` 1 to 100 % (100).
- `target`: `pixels` (default) or `mask`.
- Sample: `sample` `currentLayer` (default), `currentAndBelow` or `allLayers`, and `ignoreAdjustments` (false).
- Pattern: `pattern` 0 to 100000 (0), `patternName`, `patternScale` 1 to 1000 % (100).
- Diffusion: `diffusion` 1 to 7 (5) and `protectEdges` (true).

Each stroke gives `changedPixels`, `area`, `points` and `dabs`. A stroke that changes nothing makes no undo step.

### Stroke tools

| Command | Parameters (default) | More results |
|---|---|---|
| `retouch.cloneStamp` | Brush 50/50/25, paint, sample, target, `source` [x, y], `aligned` (true), `slot` 0 to 5 (0 = active source), all keys of `retouch.setCloneSource` | `cloneSource` |
| `retouch.healingBrush` | Brush 40/80/25, `mode` `normal`, `replace`, `multiply`, `screen`, `darken`, `lighten`, `color`, `luminosity`, `sourceType` `sampled` or `pattern`, `source`, `aligned`, `slot`, diffusion, pattern, sample | `cloneSource` |
| `retouch.spotHealing` | Brush 30/80/25, `mode` as above, `type` `contentAware`, `createTexture`, `proximityMatch`, `seed` 0 to 1000000 (1), diffusion, `sample` | `spots` |
| `retouch.patch` | `region` or the selection, `offset` [dx, dy] or `points`, `patch` `normal` or `contentAware`, `mode` `source` or `destination`, `transparent` (false), `structure` 1 to 7 (4), `color` 0 to 10 (5), `seed`, diffusion, `sample` | `offset`, `region` |
| `retouch.dodge`, `retouch.burn` | Brush 50/0/25, `range` `shadows`, `midtones` (default), `highlights`, `exposure` 1 to 100 % (50), `protectTones` (true), target | |
| `retouch.sponge` | Brush 50/0/25, `mode` `desaturate` or `saturate`, `strength` 1 to 100 % (50), `vibrance` (true) | |
| `retouch.blur` | Brush 50/0/25, `strength` 1 to 100 % (50), `radius` 0.5 to 20 px (2), target | |
| `retouch.sharpen` | As `retouch.blur` with the radius 1, `protectDetail` (true) | |
| `retouch.smudge` | Brush 50/50/5, `strength` 1 to 100 % (50), `fingerPainting` (false), `sampleAllLayers` (false), target | |
| `retouch.backgroundEraser` | Brush 50/100/25, `sampling` `continuous`, `once`, `backgroundSwatch`, `limits` `contiguous`, `discontiguous`, `findEdges`, `tolerance` 1 to 100 % (30), `protectForeground` (false), `backgroundColor` | |
| `retouch.colorReplacement` | Brush, `sampling`, `limits`, `tolerance` as above, `mode` `hue`, `saturation`, `color` (default), `luminosity`, `opacity` (100), `color` | |
| `retouch.patternStamp` | Brush 50/50/25, paint, pattern, `aligned` (true), `impressionist` (false), target | `pattern` |
| `retouch.historyBrush` | Brush 50/50/25, paint, target | |
| `retouch.artHistoryBrush` | Brush 8/60/25, `mode` `normal`, `darken`, `lighten`, `hue`, `saturation`, `color`, `luminosity`, `opacity`, `style` `tightShort`, `tightMedium`, `tightLong`, `looseMedium`, `looseLong`, `dab`, `tightCurl`, `looseCurl`, `area` 0 to 500 px (50), `tolerance` 0 to 100 % (0), `seed`, target | `lines` |
| `retouch.mixerBrush` | Brush 50/60/10, `color`, `wet` 0 to 100 % (50), `load` 1 to 100 % (50), `mix` 0 to 100 % (50), `loadAfterStroke` (true), `cleanAfterStroke` (true), `sampleAllLayers` (false) | `reservoir` |
| `retouch.gradient` | See "Gradients", paint, target | `from`, `to` |

### Commands without a stroke

| Command | Parameters (default) | Result |
|---|---|---|
| `retouch.setCloneSource` | `slot`, `source`, `sourceLayer`, `path`, `scaleX` and `scaleY` 1 to 1000 % (100), `rotation` -360 to 360 (0), `flipHorizontal`, `flipVertical`, `showOverlay` (true), `overlayOpacity` 0 to 100 % (50), `overlayClipped` (true), `overlayAutoHide`, `overlayInvert`, `overlayMode`, `reset` | The clone source |
| `retouch.setHistorySource` | `from` `layer` (default), `merged` or `opened`, `layer` | The source |
| `retouch.redEye` | `points`, `pupilSize` 1 to 100 % (50), `darkenAmount` 0 to 100 % (50), `searchRadius` 4 to 1000 px (60) | `eyes` |
| `retouch.paintBucket` | `points`, `fill` `foreground` or `pattern`, `color`, `tolerance` 0 to 255 (32), `contiguous` (true), `antiAlias` (true), `allLayers` (false), paint, pattern, target | `regionPixels` |
| `retouch.magicEraser` | `points`, `tolerance`, `contiguous`, `antiAlias`, `allLayers`, `opacity` (100) | `regionPixels` |
| `retouch.gradientLayer` | See "Gradients", `points`, `layer` (an existing gradient layer), `mode`, `opacity` | `layer`, `index` |
| `retouch.frequencySeparation` | `radius` 0.5 to 250 px (8), `method` `gaussian`, `median` (maximum 100 px), `edgePreserving`, `edge` 1 to 100 % (10) | `lowLayer`, `highLayer`, `originalLayer` |
| `retouch.dodgeBurnLayers` | `method` `grayLayer` or `curves`, `mode` `overlay` or `softLight`, `strength` 1 to 100 (30) | `layers` |
| `retouch.skinSmoothing` | `amount` 0 to 100 % (60), `radius` 2 to 100 px (12), `detail` 0.5 to 20 px (2), `texture` 0 to 200 % (100), `edge` 1 to 100 % (10), `skinOnly` (true) | `selected` |
| `retouch.removeDust` | `maxSize` 1 to 200 px (12), `threshold` 1 to 255 (24), `spots` `both`, `dark`, `light`, `seed` | `spots` |
| `retouch.removeLine` | `points` (2 or more), `width` 1 to 500 px (8), `type` `proximityMatch`, `contentAware`, `createTexture`, `seed`, diffusion, `sample` | `parts` |
| `retouch.whiten` | `region` or the selection, `part` `teeth` or `eyes`, `amount` 0 to 100 % (60), `brightness` 0 to 100 % (25), `feather` 0 to 100 px (2) | |
| `retouch.contentAwareMove` | `region` or the selection, `offset` [dx, dy], `mode` `move` or `extend`, `seed`, diffusion, `sample` | `offset` |

### Gradients

- `points`: the first point is the start and the last point is the end.
- `style`: `linear`, `radial`, `angle` (counterclockwise), `reflected`, `diamond`.
- `method`: `perceptual` (Oklab, default), `linear` (linear light), `classic` (encoded values).
- `stops`: `[{"pos": 0, "color": "#102030", "midpoint": 0.5}, ...]` or the short form `[pos, color, midpoint]`. `pos` and `midpoint` are from 0 to 1.
- `opacityStops`: `[{"pos": 0, "opacity": 100, "midpoint": 0.5}, ...]`.
- `preset`: the name of a gradient of the session. Without `stops` and `preset`, the gradient goes from the foreground color to the background color.
- `reverse` (false), `dither` (true), `transparency` (true).
- `type` `noise`: `roughness` 0 to 100 % (50), `colorModel` `rgb`, `hsb` or `lab`, `restrictColors` (true), `noiseTransparency` (false), `seed`.

## Session state

`session.v5.retouch` has these public fields:

- `sources`: five `CloneSource` values. `active_source` is the index of the active one.
- `history`: the source of the history brushes. `None` means the opened document.
- `mixer`: the paint that stays in the Mixer Brush.
- `live_gradients`: `LiveGradient` by layer id. `LiveGradient::surface(area)` gives the pixels of a gradient layer in full quality.

Functions for the user interface:

- `Stroke::begin(session, id, params)` opens the tool. `add(session, sample)` gives the rectangle to draw again. `finish(session)` makes one undo step. `cancel(session)` restores the layer.
- `Stroke::begin_with_engine(session, id, params, engine)` uses another brush engine. The engine implements `DabEngine`.
- `clone_overlay(session, cursor, area, aligned, from)` gives the overlay of the clone source.

## File formats

The project file has the chunk `retouch/gradients.json`. It is a JSON object with the layer id as the key and the parameters of `retouch.gradientLayer` as the value. The other state is a tool setting and does not go into the file.

## Method

- Healing solves the Poisson equation with a conjugate gradient solver and a multigrid preconditioner. The values at the border get a weight, so a border pixel of another object has less influence.
- The content-aware fill searches patches from a coarse to a fine picture and joins them in the gradient domain.
- The Mixer Brush uses ten spectral bands. Each color becomes the sum of a white, a secondary and a primary reflectance curve. The bands mix with K/S = (1 - R)² / (2 R). The weight of a paint is its amount multiplied by its luminance, with 0.02 as the minimum. The part that the bands cannot show mixes in linear light, so a color without a mix stays exact. A full reservoir (`load` 100) lasts for 100 brush diameters. The way decreases with the square of `load`.
- The frequency separation can change the low layer by one level. So `low + 2 * high - 255` is exactly the original value.
- The brush engine here is a small round tip. The engine of the area `stylus` can replace it through `DabEngine`.

## Checks

The last test run had 72 tests in this area: 70 passed and 2 failed. The failed tests were the content-aware mode of the Patch tool on a gradient (error 8 levels, limit 3) and the edge color of the Background Eraser. The code for both has a correction after that run.

The tests of these parts did not run yet: the two corrections, all gradient commands, frequency separation, dodge and burn layers, skin smoothing, dust removal, line removal, whitening, Content-Aware Move, the Mixer Brush and the Art History Brush. Their tests are in `tests.rs`, `gradient.rs` and `mixer.rs`.

Checks in the last run that passed:

- The Poisson solver has the same result as a direct solution with Gauss elimination on 6 small grids (largest difference below 2e-5).
- A spot on a gradient: the Healing Brush gives the gradient back with an error of 1 level at most, and Spot Healing with 3 levels at most.
- Clone with rotation, scale and flip gives the exact source pixels at known positions.
- Dodge and burn keep pure black and white with protected tones. Smudge, blur and sharpen do not change a constant color.
- The Paint Bucket fills exactly the connected region.
- A stroke in one part or in many parts gives the same pixels. Undo restores the layer. Zero-size and outside points change nothing.

The constants of the paint model in `mixer.rs` were read by a NumPy script in double precision. It gives (105.9, 157.1, 76.2) for equal parts of (30, 60, 200) and (250, 220, 40). The tests use this value. No other independent check with an external program was done.

## Performance

Not measured. The test `measure_all_tools` measures each stroke tool on 1920 x 1080 pixels with a 100 px brush:

`cargo test --release --lib studio5::retouch -- --ignored --nocapture`

## Limits

- Only pixel layers and layer masks can get paint. Painting stops at the canvas edge.
- The tools blend encoded sRGB values, also in 32-bit documents. A color value that a tool does not change keeps its exact bits. In a 16-bit document, no value is above 1. Merged samples use the float picture when a layer has float pixels. Skin smoothing limits values to the range 0 to 1.
- The maximum size of the Smudge tool is 2000 px, and of the Mixer Brush 1000 px.
- A healed area can have 16,000,000 pixels at most, and a content-aware hole 4,000,000 pixels.
- The frequency layers have 8 bits for each channel. The result is exact for opaque pixels. For transparent pixels, the compositor must clip the high layer to the low layer.
- The compositor draws a gradient layer from the description in `compositor.fills`. This description has the direction and the colors, but not the start and end points. It must call `LiveGradient::surface` to show the exact position.
- A copy of a gradient layer is a normal gradient fill, because it has a new id.
- Undo does not change the clone sources, the history source and the paint in the Mixer Brush.
