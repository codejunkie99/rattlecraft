# Layout: artboards, guides, snapping, alignment, notes and measurements

## Purpose

This area helps a person to put objects at exact positions. It has artboards, guides, rulers, grids, a snapping engine, alignment, notes, counts, measurements and frames.

All positions are document coordinates in pixels. The origin is the top left corner of the canvas.

## Commands

A command without parameters uses the default values, or it returns an error that names the missing parameter. `ids` is a list such as `[3, 5]` or the text `"3, 5"`. An empty `ids` means the active layer, if the table does not say something different. A length can be a number in pixels or a text with a unit, for example `"2.5 cm"` or `"50%"`.

### Artboards

| Command | Parameters (default) | Result |
|---|---|---|
| `layer.artboard.new` | `preset` (Custom), `width` (1920), `height` (1080), `unit` (px), `landscape` (false), `name`, `x`, `y`, `background` white, black, transparent, custom (white), `color`, `nest` (false) | `id`, `name`, `x`, `y`, `width`, `height`, `shift`, `canvas`, `nested` |
| `layer.artboard.fromLayers` | `ids`, `name`, `padding` 0 to 10000 (0), `background` (transparent), `color` | same |
| `layer.artboard.fromGroup` | `id`, `background` (transparent), `color` | same |
| `layer.artboard.move` | `id`, `x` or `dx`, `y` or `dy` | same |
| `layer.artboard.resize` | `id`, `preset`, `width`, `height`, `unit`, `landscape`, `anchor` topLeft to bottomRight (topLeft) | same |
| `layer.artboard.duplicate` | `id`, `name`, `x`, `y` | same, with the new `id` |
| `layer.artboard.delete` | `id`, `keepLayers` (false) | `removedLayers`, `artboards` |
| `layer.artboard.rename` | `id`, `name` | `name` |
| `layer.artboard.background` | `id`, `background`, `color` | `background`, `color` |
| `layer.artboard.reorder` | `id`, `direction` forward, backward, toFront, toBack (forward) | `position`, `order` |
| `layer.artboard.arrange` | `columns` 0 to 1000 (0 = automatic), `gapX` (100), `gapY` (100) | `moved`, `artboards` |
| `layer.artboard.nestLayers` | `ids` (empty = all layers) | `nested`, `layers` |
| `layer.artboard.list` | none | `count`, `artboards` |
| `layer.artboard.find` | `id`, or `x` and `y` | `artboard` |
| `file.export.artboards` | `dir`, `format` png, jpg, webp, pdf (png), `scales` 0.01 to 16 ("1"), `quality` 1 to 100 (90), `pattern` ("{name}{suffix}"), `ids` (empty = all visible artboards), `includeBackground` (true), `matte` (white), `notes` (false) | `count`, `files` with `path`, `artboard`, `scale`, `width`, `height`, `bytes` |

`shift` and `canvas` tell the caller how far the complete document moved and how large the canvas is. The canvas grows when an artboard needs it.

### Layers

| Command | Parameters (default) |
|---|---|
| `layer.move` | `ids`, `dx`, `dy`, `autoNest` (true) |
| `layer.nudge` | `ids`, `direction` left, right, up, down, `distance` 1 to 10000 (1), `large` (false) |
| `layer.setPosition` | `ids`, `x`, `y`, `unit`, `anchor` (topLeft), `relativeTo` canvas, artboard (canvas), `bounds` pixels, shape (pixels) |
| `layer.bounds` | `ids`, `bounds` (pixels) |
| `layer.linkMask` | `id`, `mask` layer, vector, both, `linked` |
| `layer.align` | `ids`, `edge` left, centerX, right, top, centerY, bottom, `to` auto, layers, selection, canvas, artboard, key (auto), `keyId`, `bounds` |
| `layer.align.leftEdges`, `.horizontalCenters`, `.rightEdges`, `.topEdges`, `.verticalCenters`, `.bottomEdges` | as `layer.align` without `edge` |
| `layer.distribute` | `ids`, `by` horizontalSpacing, verticalSpacing or an edge, `spacing`, `to`, `keyId`, `bounds` |
| `layer.distribute.leftEdges`, `.horizontalCenters`, `.rightEdges`, `.topEdges`, `.verticalCenters`, `.bottomEdges`, `.horizontally`, `.vertically` | as `layer.distribute` without `by` |
| `layer.alignOptions` | `to`, `bounds`: the default for the align commands |
| `layer.arrangeGrid` | `ids`, `columns`, `gapX`, `gapY`, `cellAlign` start, center, end, `equalCells`, `order` position, layers, `bounds` |
| `layer.tidyUp` | `ids`, `gapX`, `gapY`, `cellAlign` |

A group moves with all its layers. Linked layers move together. A linked layer mask or vector mask moves with its layer.

The module `studio5::mask_link` reads the link of the masks and changes it. The project file, the PSD file and the commands
of three other areas have their own place for the link, and this module keeps all places equal. A new mask always has a link.

`layout::drag` makes the preview of a move for each position of the pointer. The Move tool and the arrow keys of the window
end with the command `layer.move`, or with `edit.freeTransform` if there is a selection.

### Guides, rulers, grid and snapping

| Command | Parameters (default) |
|---|---|
| `view.addGuideH`, `view.addGuideV` | `pos` (empty = center) |
| `view.newGuide` | `orientation` vertical, horizontal, `position` ("50%"), `unit`, `color`, `artboard` |
| `view.moveGuide` | `id`, `position` or `delta`, `unit` |
| `view.editGuide` | `ids` or `id` (empty = all), `color`, `locked`, `hidden`, `artboard` |
| `view.deleteGuide` | `ids` or `id` |
| `view.clearGuides` | `artboard`, `keepLocked` |
| `view.lockGuides` | `locked` (empty = change to the other state) |
| `view.listGuides` | none |
| `view.newGuideLayout` | `preset`, `savedPreset`, `target` canvas, activeArtboard, allArtboards, `color`, `clear`, `columns` 0 to 1000 (8), `columnWidth`, `columnGutter` (20), `rows` (0), `rowHeight`, `rowGutter` (20), `marginTop`, `marginLeft`, `marginBottom`, `marginRight`, `unit`, `centerColumns`, `wholePixels` |
| `view.newGuidesFromShape` | `ids`, `bounds`, `edges`, `centers`, `color` |
| `view.saveGuidePreset`, `view.deleteGuidePreset`, `view.listGuidePresets` | `name` and the fields of the layout |
| `view.rulerSettings` | `unit` px, in, cm, mm, pt, pc, %, `originX`, `originY` |
| `view.rulerTicks` | `axis`, `start`, `length`, `zoom`, `minTick`, `charWidth` |
| `view.gridSettings` | `spacing`, `unit`, `subdivisions` 1 to 100, `spacingY`, `offsetX`, `offsetY`, `color`, `style` lines, dashes, dots |
| `view.pixelGrid` | `visible`, `minZoom` 100 to 6400 (500), `color` |
| `view.snapSettings` | `enabled`, `guides`, `artboards`, `canvas`, `selection`, `slices`, `layers`, `spacing`, `sizes` (all true), `grid` (false), `tolerance` 0 to 100 (8) |
| `view.snapQuery` | `x`, `y`, `width`, `height`, `handle` move or a side (move), `zoom` (1), `ids` of the moving layers |

### Notes, counts and measurements

| Command | Parameters (default) |
|---|---|
| `note.add` | `text`, `author`, `x`, `y` (empty = center), `color`, `open` |
| `note.edit` | `id`, and each field of `note.add` |
| `note.delete` | `id`, or `all` |
| `note.list` | none |
| `note.export` | `path`, `format` json, xfdf (from the file name) |
| `note.import` | `path` |
| `image.analysis.countAdd` | `x`, `y`, or `points`; `group` (0 = active group) |
| `image.analysis.countMove` | `group`, `mark`, `x`, `y` |
| `image.analysis.countRemove` | `group`, `mark` (0 = last) |
| `image.analysis.countClear` | `group`, `all` |
| `image.analysis.countGroup` | `group` (0 = new), `name`, `color`, `hidden`, `delete` |
| `image.analysis.countList` | none |
| `image.analysis.ruler` | `x1`, `y1`, `x2`, `y2`, and `x3`, `y3` for a protractor |
| `image.analysis.clearRuler` | none |
| `image.analysis.scale` | `pixels` (1), `length` (1), `unit` (px) |
| `image.analysis.measure`, `image.analysis.record` | `source` auto, selection, ruler, count (auto), `label` |
| `image.analysis.log` | none |
| `image.analysis.clearLog` | `id` (0 = all) |
| `image.analysis.exportCsv` | `path` |

### Frames

| Command | Parameters (default) |
|---|---|
| `layer.frame.new` | `shape` rectangle, ellipse, `x`, `y`, `width`, `height` (0 = canvas), `name`, `path`, `fit` fill, fit, center (fill) |
| `layer.frame.fromLayer` | `id`, `shape` |
| `layer.frame.place` | `id`, `path`, `fit` |
| `layer.frame.fit` | `id`, `fit` |
| `layer.frame.adjust` | `id`, `scale` in percent, `x`, `y` |
| `layer.frame.resize` | `id`, `width`, `height`, `refill` (true) |
| `layer.frame.release` | `id` |
| `layer.frame.list` | none |

## Session state

The state is `session.v5.layout`.

- `content` has the artboards, guides, frames, notes, counts, the ruler line, the measurement scale, the measurement log and the mask links. It belongs to the document: undo restores it, and the project file stores it.
- `view` has the rulers, the grid and the pixel grid. `prefs` has the guide color, guide presets, automatic nesting, align options and snapping. These are settings: a change adds no undo step, and the project file does not store them.

The history compares the data of `save_chunks` before and after a command. A difference adds an undo step. Thus `save_chunks` writes only values that undo restores.

Functions for the UI:

- `artboards::live(session, doc)` gives the artboards with their present rectangles.
- `artboards::artboard_of(session, layer)` and `artboards::artboard_at(session, x, y)` find an artboard.
- `artboards::render_artboard(session, id, scale)` draws one artboard.
- `artboards::composite(session, doc, base)` draws a document with artboards. `base` draws a document without artboards.
- `guides::current(content, doc)` gives the guides. Do not draw hidden guides.
- `rulers::ruler_ticks(unit, scale, origin, view, style)` and `rulers::grid_lines(grid, vertical, scale, view, min_gap)` give the lines to draw.
- `snap::Scene::collect(session, moving)` reads all targets when a drag starts. `scene.snap(rect, handle, zoom)` gives the new position, the smart guide lines and the distance labels for each move of the pointer.
- `canvas::canvas_changed(session, map)` moves all objects of this area after another command changed the canvas.
- `notes::pdf_annotations(notes, area, ppi)` gives annotation dictionaries for a PDF page.

## Decisions

- An artboard is a group at the root of the document. The opacity, blend mode and mask of this group have no effect.
- A layer goes to the artboard that contains at least half of its visible pixels.
- `Document::guides` always has the visible guides with whole positions, for the old UI. A change of the old list goes into this area at the next command.
- When two snap targets have the same distance, the order is: guide, artboard, canvas, selection, slice, layer edge, layer center, equal spacing, equal size. The grid is used only when nothing else is near.
- A pixel is in a measurement when at least 50 % of it is selected. The gray values are from the visible image on white.
- The perimeter goes through the middle of the pixel steps, and it includes the edges of holes. A rectangle has its exact perimeter.
- The program never fills in an author name.

## File formats

- The project file has the chunk `state` with JSON, and one chunk `frame-<layer id>` for each placed image: width and height with 32 bits each (little endian), then RGBA pixels with zlib compression.
- The CSV file of the measurement log is UTF-8 text by RFC 4180 with CRLF line ends.
- Notes go to JSON or to XFDF (ISO 19444-1).
- A PDF file from the artboard export has PDF version 1.7 and one page. The image has Flate compression, and a soft mask if it is transparent.

## Checks

- The complete test run of the merged engine includes all tests of this area. The result is in the [test report](../TEST_REPORT.md).
- The ruler test checks more than 10,000 views. No labels and no ticks overlap.
- An independent Python program checked the rule for the perimeter. The error for circles with a radius from 10 to 200 pixels is less than 0.6 %. Rectangles are exact.
- The first run of all tests of the merged engine found four failures in this area. Two were defects: the settings of the view and the guide presets added an undo step. Two tests had a wrong expected value. All four are corrected.
- No other program has read the exported PNG, JPEG, WebP, PDF, XFDF and CSV files yet.

## Performance

There is no measurement yet. The test `one_call_is_fast_with_200_layers` checks that one call of `Scene::snap` needs less than 1 ms with 200 layers.

## Limits

- The compositor does not call `artboards::composite` yet. The canvas shows the layers of an artboard without its background and without a cut at its edges. `render_artboard` and the export are correct without this change.
- The commands for crop, canvas size, image size and rotation do not call `canvas::canvas_changed` yet.
- The PDF export writes one file for each artboard. There is no file with many pages.
- A frame has the shape of a rectangle or an ellipse. A path cannot be a frame.
- A document can have at most 1,000 artboards, 100,000 guides, 10,000 notes, 1,000 count groups and 100,000 records.
