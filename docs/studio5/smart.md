# Smart objects and smart filters

**Status:** The geometry and the resampling passed their 25 tests. The tests of the other parts
did not run when this page was written.

## Purpose

A smart object is a layer that shows the content of a source. The source is an embedded file, an
embedded document, or a linked file. Four corner points, an optional warp mesh and a list of smart
filters make the pixels of the layer. The source does not change. Thus an object at 10 % gets its
original pixels back at 100 %.

## Commands

All commands accept `layer` (the id of a layer). Without `layer`, a command uses the active layer.
A command that fails does not change the document or the history. Each command returns the
description of the smart object, unless the table shows another result.

| Id | Parameters (range, default) | Result |
| --- | --- | --- |
| `file.placeEmbedded` | `path`; `fit`: auto, contain, cover, actual (auto) | New layer above the active layer |
| `file.placeLinked` | `path`; `fit` (auto) | New layer with a link to the file |
| `layer.smartObjects.convertToSmartObject` | `layers`: list of ids (active layer) | New layer with a new id |
| `layer.smartObjects.newViaCopy` | none | Copy with its own content |
| `layer.smartObjects.editContents` | none | The session shows the content. Returns `document`, `width`, `height`, `layers` |
| `layer.smartObjects.commitContents` | none | Writes the content back. Returns `updatedLayers` |
| `layer.smartObjects.cancelContents` | none | Returns to the document without the changes |
| `layer.smartObjects.exportContents` | `path` (default output folder); `quality` 1 to 100 (95) | `path`, `bytes`, `type`, `originalBytes` |
| `layer.smartObjects.replaceContents` | `path` | Also `updatedLayers` |
| `layer.smartObjects.relinkToFile` | `path` | Also `updatedLayers` |
| `layer.smartObjects.embedLinked` | `usePreview` (false) | `sources`, `updatedLayers` |
| `layer.smartObjects.embedAllLinked` | `usePreview` (false) | `sources`, `updatedLayers` |
| `layer.smartObjects.updateModified` | none | `checked`, `updatedLayers`, `missing` |
| `layer.smartObjects.updateAllModified` | none | `checked`, `updatedLayers`, `missing` |
| `layer.smartObjects.convertToLinked` | `path` (default output folder) | `path`, `layers` |
| `layer.smartObjects.convertToLayers` | none | `layers`, `notes` |
| `layer.smartObjects.rasterize` | none | `layer`, `width`, `height` |
| `layer.smartObjects.setTransform` | `scaleX`, `scaleY` -10000 to 10000 %, not 0; `rotate` -360 to 360; `skew` -85 to 85; `x`, `y`: center in pixels; `quad`; `mesh`; `sampling`: nearest, bilinear, bicubic, bicubicSmoother, bicubicSharper | A value that is missing stays as it is |
| `layer.smartObjects.resetTransform` | none | 100 %, no rotation, no warp, same center |
| `layer.smartObjects.stackMode` | `mode`: none, entropy, kurtosis, maximum, mean, median, minimum, range, skewness, standardDeviation, summation, variance (none) | |
| `layer.smartObjects.info` | `all` (false) | With `all`: the list `smartObjects` |
| `layer.smartObjects.addFilter` | `filter` (gaussianBlur); `param` (4) for the short names; `values`; `blend` (normal); `opacity` 0 to 100 (100); `enabled` (true); `index` (last); `seed` (1) | Also `index` |
| `layer.smartObjects.toggleFilter` | `index` (0); `enabled` (the opposite) | |
| `layer.smartObjects.removeFilter` | `index` (0) | |
| `layer.smartFilters.edit` | `index` (0); `values`; `blend`; `opacity`; `enabled`; `seed` | A value that is missing stays as it is |
| `layer.smartFilters.blending` | `index` (0); `blend`; `opacity` 0 to 100 | |
| `layer.smartFilters.move` | `from` (0); `to` (0) | |
| `layer.smartFilters.toggleAll` | `enabled` (the opposite) | |
| `layer.smartFilters.clear` | none | |
| `layer.smartFilters.addMask` | `value` 0 to 255 (255) | Uses the selection, if there is one |
| `layer.smartFilters.toggleMask` | `enabled` (the opposite); `linked` | |
| `layer.smartFilters.editMask` | `operation`: fill, invert, selection, paint (fill); `value` 0 to 255 (0); for paint: `points`, `radius` 0.5 to 5000 (20), `hardness` 0 to 100 (100) | The selection limits fill, invert and paint |
| `layer.smartFilters.deleteMask` | none | |
| `layer.smartFilters.copyTo` | `to`: layer id; `replace` (false) | The description of the other layer |
| `layer.smartFilters.available` | none | `count`, `filters` |

`quad` is a list of four points `[x, y]` in document pixels: top left, top right, bottom right, bottom
left. The points must form a convex shape.

`mesh` is an object with `columns` and `rows` (1 to 64) and `points`: `(3 * columns + 1) * (3 * rows + 1)`
points `[x, y]` in source pixels, row by row. `xStops` and `yStops` are optional patch borders from 0 to 1.
The value `null` removes the mesh.

### Smart filters

The first filter of the list runs first. A filter id can be:

1. an id of the filter registry,
2. a short name of version 4, for example `gaussianBlur`, with `param`,
3. a command that starts with `filter.` or `image.adjustments.`, or `image.autoTone`.

A command that opens a dialog, changes the size of the image or adds a layer cannot be a smart filter.
A filter without code stays in the list, has no effect, and gives a warning in `warnings`.

The first filter on an object takes the active selection as the filter mask.

A blur from the registry gets a transparent border, so that it can go over the edge of the object. An
edge on or outside the canvas gets no border.

### Bit depth

In a document with 8 bits per channel, all steps use 8 bits. In a document with 16 or 32 bits per channel, the
engine uses float pixels from the content to the canvas:

1. The content gives its flat float pixels (`SmartSource::float_pixels`). Content with 8 bits gives its 8-bit values.
2. The transform uses the same weights as the 8-bit path (`resample/float.rs`). A move by whole pixels keeps each bit.
3. Each smart filter with a float version uses it. A command runs in a temporary document with the same depth.
   Each other filter works with an 8-bit copy, and only the values that it changed get 8 bits. `warnings` in the
   result names these filters.
4. The engine stores the result with `deep::store`, which also writes the 8-bit copy of the layer.

The values have the transfer curve of the document: encoded for 16 bits, linear light for 32 bits. The engine frees
the float pixels of the content and of the transform after each drawing. Thus a filter change in such a document
decodes the content again.

### Filter commands on a smart object

When the active layer is a smart object, these commands add a smart filter and do not change the source:

- all filters of the registry (core, gallery, looks) and `filter.last`,
- `filter.filterGallery` with `entries`,
- `image.adjustments.*` and `image.autoTone`,
- `filter.cameraRaw` with settings. Without settings, the command only opens the dialog,
- `filter.lensCorrection` with settings, `filter.liquify`, `filter.faceLiquify`,
- `filter.deep.*` and `filter.shaderPluginRun`.

The result is the description of the smart object, with `smartFilter` (the id) and `index`. `ignored` has the
options that have no effect on a smart object: `edgeMode`, `extendBounds`, `filterMask`, `filterMaskInvert`,
`saveMesh`, `saveAs`.

Displace, Lens Blur, Match Color (`sourceLayer`) and the Filter Gallery (`textureLayer`) can read a second image
from the document. The filter reads this image each time the engine draws the object. When the layer or the
channel does not exist any more, the filter uses its last copy. The project file contains the copy.

The points of Liquify have document coordinates. They follow a move of the object, but not a scale or a rotation.
Camera Raw and Lens Correction keep a copy of the lens profile.

With `target` = mask, selection or alpha, a filter changes the mask or the selection as on other layers. A filter
for one channel or for the transparency gives an error.

Commands that write pixels directly (`edit::edit_active`) refuse smart objects and live shapes. The message names
Rasterize Layer.

## Session state

`session.v5.smart` has:

- `objects`: smart objects by layer id: `source`, `quad`, `mesh`, `sampling`, `stack_mode`, `filters`, `warnings`.
- `sources`: contents by id. Objects with the same source id change together.
- `edit`: this document is the content of a smart object.

Functions in `studio5::smart`:

| Function | Use |
| --- | --- |
| `source_of(session, layer)` | The source of a layer |
| `set_transform(session, layer, quad)` | New corner points, without an undo step |
| `preview_transform(session, layer, quad)` | Quick pixels during a drag. The document does not change |
| `transform_document(session, map)` | For a new image size, a crop or a rotation of the canvas |
| `render(session, layer)` | Draws the object again when its content changed |
| `sync(session)` | Finds layers that other areas copied, moved or deleted |
| `open_contents(session, layer)`, `commit_contents(session, document)` | Edit the content in its own tab |
| `apply_as_smart_filter(session, id, params)` | A filter command on a smart object. `None`: not a smart object |
| `filter_params(id)` | The parameters for the dialog of a filter |
| `filter_mask_in_document(session, layer)`, `set_filter_mask(session, layer, mask)` | Paint on the filter mask |
| `bounds(session, layer)` | The document rectangle of the pixels |
| `interchange::export(session)`, `interchange::import(session, sources, layers)` | Neutral data for PSD files |

## File formats

The project file has these chunks in the area `smart`:

- `objects.json`: version 1. Objects, sources, filters, corner points.
  A coordinate is a JSON number. If the JSON reader would change the last bit of the number, the file has the
  coordinate as a text, so a load gives the same bits. For the settings of a filter, the list `exact` has such
  numbers: a JSON pointer and the text.
- `blob/<n>`: file bytes, compressed pixels (RGBA) and compressed masks. An image starts with its width and
  height (32 bits, little endian).

The file has each source one time. It also has the pixels of a source for linked files, and for a document
that the project format does not keep exactly. An error in the chunks leaves the state as it was.

## Decisions

- Filters run after the transform, in document pixels.
- A linked file is checked when the document opens and when a smart object command needs it. All file access
  uses the file policy of the session.
- The conversion of adjustment layers puts a copy of the layers below into the content, so that the document
  looks the same.
- If a command of another area changed the pixels of a smart object, the next smart object command draws the
  object from its source again.

## Checks

- Unit tests of the geometry, the hash and the resampling: 25 passed.
- The tests for commands, filters, masks, links, chunks, stack modes and version 4 objects are written. They
  did not run yet.
- No check with an independent program ran.

## Performance

Not measured.

## Limits

- In a document with 16 or 32 bits, these parts still use 8 bits: a stack mode, Convert to Layers of an object
  with a scale or a rotation, the second image of a filter, and the preview during a transform.
- A change of the bit depth of the document does not draw the objects again. The next change of an object does.
- Smart objects can contain other smart objects up to a depth of 10.
- One object can have up to 100 filters.
- Liquify cannot move color over the edge of the object. It cannot read the selection, the layer mask or the last
  mesh of the document.
- A shader that reads other layers as textures gives an error. The texture "composite" is the object itself.
- The Blur Gallery and Liquify windows change pixels directly, so they refuse a smart object.
- Convert to Layers does not keep smart filters. With a transform that is not a move by whole pixels, text and
  shapes become pixels. The result `notes` reports both.
- The conversion of an adjustment layer changes the look where the layers below are partly transparent.
- If the engine cannot decode a content from another program, the object uses the saved pixels.
