# Compositor

## Purpose

The compositor draws the layer tree. It uses 32-bit floating point values. It draws groups,
clipping groups, masks, blend modes, blending options, layer effects, adjustment layers and
fill layers. It also has the commands for layers, masks, fill layers, layer styles and channels.

**Status:** The last change is the connection to the other areas (see "Connections"). No test ran
after this change. This page describes the code. It does not describe verified behaviour.

## Commands

All commands accept `layer` (one layer id) or `layers` (a list of layer ids). Without them, a
command uses the layers of `layer.select`, or the active layer. Exceptions: `layer.new.*`,
`layer.newFillLayer.*`, `layer.matting.*`, `layer.reorder`, `layer.stampVisible`,
`layer.mergeVisible`, `layer.flattenImage` and `channels.*`. Each result has `ok` and the ids of
the changed layers. Opacity of an effect is in percent.

| Command | Parameters (range, default) |
|---|---|
| `layer.select`, `layer.selectSimilar` | none |
| `layer.new.layer`, `layer.new.group`, `layer.groupLayers` | `name` |
| `layer.rename` | `name` (necessary) |
| `layer.duplicateLayer`, `layer.delete.layer`, `layer.ungroupLayers`, `layer.linkLayers`, `layer.unlinkLayers`, `layer.hideOthers` | none |
| `layer.moveToGroup` | `group` (layer id, 0 = no group) |
| `layer.reorder` | `from`, `to` (positions in the list) |
| `layer.arrange.bringForward`, `.sendBackward`, `.bringToFront`, `.sendToBack` | none |
| `layer.mergeDown`, `layer.mergeGroup`, `layer.mergeVisible`, `layer.stampVisible`, `layer.flattenImage`, `layer.rasterizeLayer` | none |
| `layer.setOpacity`, `layer.setFillOpacity` | `opacity` (0 to 255, 255) |
| `layer.setBlendMode` | `blend` (name) or `mode` (name or number 0 to 33) |
| `layer.toggleVisible` | `visible` |
| `layer.clippingMask` | `clipped` |
| `layer.setLocks` | `pixels`, `position`, `transparency`, `all` (false) |
| `layer.setColorLabel` | `label` (0 to 7, 0) |
| `layer.new.layerViaCopy`, `layer.new.layerViaCut` | none. They use the selection. |
| `layer.matting.defringe` | `width` (1 to 64, 1) |
| `layer.matting.removeWhiteMatte`, `.removeBlackMatte` | none |
| `layer.layerMask.revealAll`, `.hideAll`, `.revealSelection`, `.hideSelection`, `.fromTransparency`, `.apply`, `.invert`, `.delete` | none |
| `layer.layerMask.toggleEnabled` | `enabled` |
| `layer.layerMask.setOptions` | `density` (0 to 100, 100), `feather` (0 to 1000, 0), `linked` (true), `vectorDensity`, `vectorFeather`, `vectorEnabled` |
| `layer.layerMask.copyTo` | `target` (layer id) |
| `layer.newFillLayer.solidColor` | `color` (foreground color) |
| `layer.newFillLayer.gradient` | the gradient parameters |
| `layer.newFillLayer.pattern` | `pattern` (name), `scale` (1 to 1000, 100) |
| `layer.layerStyle.dropShadow`, `.innerShadow` | `enabled`, `blend`, `color`, `opacity`, `angle`, `useGlobalLight`, `distance` (0 to 30000, 5), `spread`, `size` (0 to 250, 5), `noise`, `knocksOut`, `contour`, `index` |
| `layer.layerStyle.outerGlow`, `.innerGlow` | `enabled`, `blend`, `color` or `stops`, `opacity`, `spread`, `size` (0 to 250, 7), `noise`, `range` (1 to 100, 50), `jitter`, `precise`, `center`, `contour` |
| `layer.layerStyle.bevelEmboss` | `enabled`, `style`, `technique`, `depth` (1 to 1000, 100), `up`, `size` (0 to 250, 7), `soften` (0 to 16, 0), `angle`, `altitude` (0 to 90, 30), `useGlobalLight`, `highlightColor`, `highlightOpacity`, `shadowColor`, `shadowOpacity`, `contour`, `gloss`, `texture`, `textureDepth`, `textureInvert` |
| `layer.layerStyle.satin` | `enabled`, `blend`, `color`, `opacity`, `angle` (19), `distance` (0 to 250, 11), `size` (0 to 250, 14), `invert`, `contour` |
| `layer.layerStyle.colorOverlay` | `enabled`, `blend`, `color`, `opacity`, `add` |
| `layer.layerStyle.gradientOverlay` | `enabled`, `blend`, `opacity`, `add`, the gradient parameters |
| `layer.layerStyle.patternOverlay` | `enabled`, `blend`, `opacity`, `add`, `pattern`, `scale`, `linkWithLayer` |
| `layer.layerStyle.stroke` | `enabled`, `size` (1 to 250, 3), `position`, `blend`, `opacity`, `color` or `stops` or `pattern`, `index` |
| `layer.layerStyle.blendingOptions` | `knockout`, `red`, `green`, `blue`, `blendInteriorAsGroup`, `blendClippedAsGroup`, `transparencyShapesLayer`, `layerMaskHidesEffects`, `vectorMaskHidesEffects`, `strokeOverprint`, `blendIf` |
| `layer.layerStyle.get`, `.set` | `.set`: `style` and `options` in the JSON form of `.get` |
| `layer.layerStyle.copy`, `.paste`, `.clearLayerStyle`, `.rasterize`, `.presets` | none |
| `layer.layerStyle.scaleEffects` | `scale` (1 to 1000, 100) |
| `layer.layerStyle.globalLight` | `angle` (-360 to 360, 120), `altitude` (0 to 90, 30) |
| `layer.layerStyle.applyPreset` | `name` (one of the names of `.presets`) |
| `channels.toggleVisibility`, `channels.solo` | `index` (0 to 3) |

Gradient parameters: `stops` (a list of `[position, color, opacity]`) or `startColor` and
`endColor`, `style`, `angle`, `scale`, `reverse`, `alignWithLayer`, `dither`.
`contour` and `gloss` are lists of `[x, y]` points from 0 to 1.
`blendIf` is a list of 4 objects (gray, red, green, blue). Each object has `this_layer` and
`underlying` with 4 values from 0 to 255 in ascending order.

`dropShadow`, `outerGlow` and `colorOverlay` without parameters switch the effect of the base
format, if the layer has no style. A different effect command without parameters switches an
effect that exists, or adds the effect with its defaults.

### Several layers

The commands for layers and styles read `layerIds`, a list of layer ids. Without it, they use
`layer`, the selected layers or the active layer. Each command makes one undo step.

### Saved styles

`layer.layerStyle.saveStyle`, `renameStyle`, `deleteStyle`, `exportStyles` and `importStyles`
manage the styles of the user. `applyPreset` also finds them by name.

## Session state

`session.v5.compositor` has these fields: `styles`, `fills`, `options`, `masks` (by layer id),
`links`, `selected`, `global_light`, `copied` and `cache`.

Functions for the UI:

- `composite_output(session)`: the document in 8 bits.
- `composite_doc(session, doc)`: a different version of the document.
- `composite_output_deep(session)`: the document in 32-bit floating point.
- `composite_region(session, x, y, w, h)`: a part of the document without view settings.
- `composite_view(session)`: the document with view settings.
- `update_view(session, picture, x, y, w, h)`: draws only the tiles of a rectangle again in a picture of
  `composite_view`. A brush uses it for each dab. The change must be in the active layer or in its mask. The
  result is `false`, and the picture stays, when an effect, a soft mask, an artboard, a spot channel or an
  exposure can move the change to other positions. A debug build compares the result with a complete picture.
- `commands::style_of(session, id)`: the style and the blending options of a layer.
- `linked(session, id)` and `linked_all(session, ids)`: the layers that move together.
- `cache.stats()`: the number of entries and the memory of the cache.

## Connections

- Adjustment layers use `v5.adjust.adjustment_for_layer(layer)`: all 16 types with all
  parameters. A document with 16 bits uses `apply_row`, and a document with 32 bits uses
  `apply_row_linear`. A document with 8 bits uses `apply_row_u8` if the adjustment has dither.
- A gradient layer of `v5.retouch.live_gradients` has priority over the entry in `fills`.
- `composite_doc` draws artboards with `layout::artboards::composite`.
- `composite_view` draws the spot channels with `select::channels::draw_spots`. The export
  functions do not draw them. The view of a single channel does not show them.
- Duplicate, layer via copy and layer via cut copy the data of the areas `adjust`, `vector`,
  `smart`, `deep`, `retouch`, `scene3d`, `layout` and `motion`. Delete and merge remove it.
- `studio_pro3::export_ora_session` and `studio_pro4::export_animated_gif_session` draw with
  this compositor. The functions without a session draw without styles.

## File formats

The block `compositor.json` has styles, fills, options, mask options, links and the global light.
Each pattern has a block `compositor.pattern.N`: width, height and name length (32-bit,
little-endian), the name (UTF-8), and RGBA pixels. After a file opens, the program removes the
entries of layers that do not exist.

## Checks

The complete test run of the merged engine includes all tests of this area. The result is in the
[test report](../TEST_REPORT.md).

The sizes of shadows, glows and bevels, the range of a glow and the smoothness of a gradient use rules that come from
measurements of files that Photoshop wrote. [`psd.md`](psd.md) has these rules. It also compares the pictures of PSD
files with the merged image in the file. The satin and the techniques "Chisel" have no measurement.

## Performance

Not measured.

## Limits

- `layer.layerStyle.createLayers` returns `difference`: the largest difference to the old picture
  in 8-bit levels. It can be above 1, for example for a stroke with an opacity below 100 percent.
- The commands of other areas that move layers must call `linked` or `linked_all`.
- Saved styles stay in the program until it ends. Export them to keep them. An `.asl` file has no
  blending options, and a `.json` file has no pattern pixels.
- A copy of a type layer keeps only the values of its `TypeLayerSpec`. The area `typography` has
  no public function that copies or removes the text model of a layer.
- The area `scene3d` has no public function that removes a scene. The scene of a deleted or
  rasterized layer stays in the state.
- With artboards, `composite_output_deep` has the precision of 8 bits per channel, and
  `composite_region` draws the complete document.
- Merge commands cut the pixels at the edge of the document.
- The satin and the bevel of the base format become the nearest new effect. The look is not equal.
- The stroke of the base format is visible now. The old renderer did not draw it.
- A knockout in an isolated group stops at transparency.
