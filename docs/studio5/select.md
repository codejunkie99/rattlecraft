# Selections, channels, fill and stroke

## Purpose

This area makes and changes selections. It also has the commands for saved channels, spot
channels, Apply Image, Calculations, Fill, and Stroke.

A selection is a mask with 8 bits for each pixel in document coordinates. The value 255 is
"selected" and the value 0 is "not selected". The pixels at an edge have values between them.
The module is `rust-engine/src/studio5/select/`.

## Commands

### Common parameters

| Parameter | Values (default) | Function |
|---|---|---|
| `mode` | `new`, `add`, `subtract`, `intersect` (`new`) | Combines the result with the selection |
| `feather` | 0 to 1000 pixels (0) | Blurs the edge. The value is the standard deviation |
| `antiAlias` | bool (true) | False gives hard edges: at least 50 % of the pixel must be in the shape |
| `sampleAllLayers` | bool (true) | True reads the merged image. False reads the active layer |
| `sampleSize` | 1, 3, 5, 11, 31, 51, 101 (1) | Side of the square that gives a sample color |
| `applyAtCanvasBounds` | bool (false) | True: the side of the canvas is an edge of the selection |
| `blendMode` | the names of the blend modes (`normal`) | Blend mode |
| `opacity` | 0 to 100 % (100) | Opacity |
| `channel` | name, or number from 0 | A saved channel |

Partial values multiply. `add` gives a + b − ab, `subtract` gives a (1 − b), and `intersect`
gives ab.

Each command that changes the selection returns this result: `hasSelection`, `empty`,
`selected` (pixels with a value above 0), `area` (sum of the values divided by 255), `bounds`
(`x`, `y`, `w`, `h`), and `message` when it is necessary.

An operation that removes all pixels returns `"empty": true`. Then the document has no
selection. A command that needs a selection returns an error if there is none. Each change of
the selection is one undo step.

### Selection tools

| Command | Parameters (default) |
|---|---|
| `select.info` | None. Reads the selection |
| `select.all`, `select.deselect`, `select.reselect`, `select.inverse` | None. Inverse without a selection selects all pixels |
| `select.rect`, `select.ellipse` | `x`, `y` (0), `w`, `h` (0 = half of the canvas), `style` (`normal`, `fixedRatio`, `fixedSize`), `ratioW`, `ratioH` (1), `fromCenter` (false), `mode`, `feather`, `antiAlias` |
| `select.singleRow` | `y` (0), `mode`, `feather` |
| `select.singleColumn` | `x` (0), `mode`, `feather` |
| `select.lasso`, `select.polygonalLasso` | `points` (necessary: a list of `[x, y]`, 3 or more), `fillRule` (`nonZero`, `evenOdd`), `mode`, `feather`, `antiAlias` |
| `select.magneticLasso` | `points` (necessary), `width` 1 to 256 (10), `contrast` 1 to 100 % (10), `frequency` 0 to 100 (57), `sampleAllLayers`, `mode`, `feather`, `antiAlias` |
| `select.magicWand` | `x`, `y` (0), `tolerance` 0 to 255 (28), `contiguous` (true), `antiAlias`, `sampleSize`, `sampleAllLayers`, `mode` |
| `select.quickSelect` | `points` or `x` and `y` (necessary), `radius` 0.5 to 2500 (15), `autoEnhance` (true), `sampleAllLayers`, `mode` (`new`, `add`, `subtract`) |
| `select.colorRange` | See below |
| `select.focusArea` | `range` 0 to 8 pixels (0 = automatic), `noise` 0 to 50 (0 = automatic), `softenEdge` (true), `sampleAllLayers`, `mode` |
| `select.sky` | `softenEdge` (true), `sampleAllLayers`, `mode`. The result has `"method": "rules"` |

`select.colorRange` has these parameters:

- `select`: `sampledColors` (default), `reds`, `yellows`, `greens`, `cyans`, `blues`,
  `magentas`, `highlights`, `midtones`, `shadows`, `skinTones`, `outOfGamut`.
- `plus`, `minus`: lists of samples. A sample is a point `[x, y]`, a color (`"#rrggbb"` or
  `[r, g, b]`), or an object with `x`, `y`, and `color`. Without `plus`, the sample is
  `color`, or `r`, `g`, and `b`, or the foreground color.
- `fuzziness`: 0 to 255 (45). A color with a CIE76 distance of `fuzziness / 2` is not selected.
- `toneFuzziness`: 0 to 100 % (20). `highlightsFrom` (190), `midtonesFrom` (105),
  `midtonesTo` (150), `shadowsTo` (65): levels from 0 to 255.
- `localized` (false), `clusterRange` 0 to 100 % (100): the distance from a sample.
- `invert` (false), `sampleSize`, `sampleAllLayers`, `mode`.

### Commands that change a selection

| Command | Parameters (default) |
|---|---|
| `select.modify.expand` | `radius` 0 to 500 (4) |
| `select.modify.contract` | `radius` 0 to 500 (4), `applyAtCanvasBounds` |
| `select.modify.feather` | `radius` 0 to 1000 (5), `applyAtCanvasBounds` |
| `select.modify.smooth` | `radius` 0 to 500 (3), `applyAtCanvasBounds` |
| `select.modify.border` | `width` 1 to 400 (6), `soft` (false), `applyAtCanvasBounds` |
| `select.grow`, `select.similar` | `tolerance` 0 to 255 (32), `antiAlias`, `sampleAllLayers` |
| `select.move` | `dx`, `dy` (0) |
| `select.transformSelection` | `dx`, `dy` (0), `scaleX`, `scaleY` in % (100), `rotate`, `skewX`, `skewY` in degrees (0), `originX`, `originY` (center), or `matrix` (6 or 9 numbers), or `quad` (4 points) |
| `select.selectAndMask` | See below |

`select.selectAndMask` has these parameters:

- `radius`: 0 to 250 (0). The width of the band on each side of the edge. In the band, the
  command calculates the opacity of each pixel from the image.
- `smartRadius` (false): the band is thin at sharp edges.
- `strokes`: a list of `{"mode": "refine" | "restore", "radius", "points"}`. `refine` adds the
  painted area to the band. `restore` gives the original edge back.
- `smooth` 0 to 100 (0), `feather` 0 to 1000 (0), `contrast` 0 to 100 % (0), `shiftEdge` −100 to
  100 % (0).
- `decontaminate` (false), `decontaminateAmount` 0 to 100 % (100): replaces the colors at the
  edge with the color of the object. It has an effect on the outputs with a new layer or a new
  document.
- `output`: `selection` (default), `layerMask`, `newLayer`, `newLayerWithMask`, `newDocument`.
  `newDocument` writes a PNG file to `path` and does not change the open document. `name` is
  the name of the new layer.

### Selections from other data

| Command | Parameters (default) |
|---|---|
| `select.layerTransparency`, `select.layerMask` | `layerId`, or `layer`: name or number from the bottom (active layer), `invert`, `mode` |
| `select.fromChannel` | `source` (`merged`, `active`, name or number of a layer), `channel` (`luminosity`, `red`, `green`, `blue`, `transparency`, `mask`, `selection`, or a saved channel), `invert`, `mode` |
| `select.fromPath` | `path`: name or number (active path), `fillRule`, `mode`, `feather`, `antiAlias` |
| `select.luminosity` | `tones` (`lights`, `darks`, `midtones`), `level` 1 to 16 (1), `invert`, `sampleAllLayers`, `mode` |
| `select.allLayers`, `select.deselectLayers` | None. The first command returns the ids of the layers that can move |

### Channels

| Command | Parameters (default) |
|---|---|
| `select.saveSelection` | `operation` (`new`, `replace`, `add`, `subtract`, `intersect`), `name` for a new channel, `channel` for the other operations |
| `select.loadSelection` | `channel` (0), `invert`, `mode` |
| `select.saveToAlpha`, `select.loadFromAlpha` | `name`; `index` (0), `invert`, `mode`. The base commands |
| `channels.duplicate` | `channel`, `name`, `invert` |
| `channels.delete`, `channels.invert` | `channel` |
| `channels.rename` | `channel`, `name` |
| `channels.newSpot` | `name`, `color` (red), `solidity` 0 to 100 % (0). The ink covers the selection |
| `channels.spotOptions` | `channel`, `color`, `solidity` |
| `channels.split` | `source` (`merged`), `to` (`layers`, `channels`) |
| `channels.merge` | `red`, `green`, `blue`: a saved channel or a layer (`Red`, `Green`, `Blue`), `name` |
| `image.applyImage` | `source` (`merged`), `channel` (`rgb`), `invert`, `blendMode` (`multiply`), `opacity`, `scale` 1 to 2 (1), `offset` −255 to 255 (0), `preserveTransparency`, `maskSource`, `maskChannel`, `maskInvert` |
| `image.calculations` | `source1`, `channel1`, `invert1`, `source2`, `channel2`, `invert2`, `blendMode` (`multiply`), `opacity`, `scale`, `offset`, `maskSource`, `maskChannel`, `maskInvert`, `result` (`newChannel`, `selection`, `newLayer`), `name` |

`scale` and `offset` have an effect on the modes `linearDodge` and `subtract`: the result is
(a ± b) / scale + offset.

### Fill and stroke

| Command | Parameters (default) |
|---|---|
| `edit.fill` | `contents` (`foreground`, `background`, `color`, `black`, `gray50`, `white`, `pattern`, `history`), `color`, `pattern`: name or number (first pattern), `patternX`, `patternY` (0), `historyStep` (0 = the oldest state), `blendMode`, `opacity`, `preserveTransparency` (false) |
| `edit.stroke` | `width` 0.1 to 500 (3), `color` (foreground), `position` (`inside`, `center`, `outside`; `center`), `blendMode`, `opacity`, `preserveTransparency` (false) |

A stroke without a selection follows the edge of the pixels on the layer. If the layer is
smaller than the painted area, the layer becomes larger. A layer with locked transparency
always keeps its transparency.

## Session state

The state is `StudioSession::v5.select`.

| Item | Function |
|---|---|
| `last` | The last selection, for Reselect |
| `spots` | Name of a spot channel and its solidity |
| `layers` | The ids from `select.allLayers` |
| `quick`, `stroke` | The regions of the image and the active stroke of Quick Selection |

Functions for the UI (in `studio5::select`):

| Function | Use |
|---|---|
| `contour::outline(&Mask8)` | Closed lines at the 50 % level for the marching ants |
| `contour::overlay_pixels(&Mask8, Rgba8, Cover)`, `contour::blend_overlay` | Quick mask overlay |
| `view::render(View, &Surface, &Mask8, Rgba8)` | Marching ants, overlay, on black, on white, black and white, on layers |
| `mask::current(&StudioSession)`, `mask::stats(&Mask8)` | The selection and its bounds |
| `quick::prepare`, `quick::begin`, `quick::extend`, `quick::finish` | A stroke of Quick Selection. The stroke is one undo step |
| `livewire::EdgeMap::new`, `livewire::LiveWire` (`move_to`, `click`, `path`, `delete_anchor`, `close`) | The magnetic lasso, point by point |
| `color_range(&mut StudioSession, &Params)` | The Color Range mask without a change of the document |
| `refine::Options`, `refine::band`, `refine::refine`, `refine::decontaminate` | Preview of Select and Mask |
| `channels::draw_spots(&StudioSession, &mut Surface)` | Draws the visible spot inks on an image |
| `set_object_selector`, `select_object` | Connection to the object selection of the `ai` area |

## File formats

The project file gets one block with the name `select.spots`: a JSON object with the name and
the solidity of each spot channel. `newDocument` writes PNG files.

