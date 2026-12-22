# Vector area

## Purpose

The vector area gives the editor paths, Boolean operations on curves, strokes, live shapes, vector
masks, image trace, and SVG import and export. The code is in `rust-engine/src/studio5/vector/`.
The polygon rasterizer is in `rust-engine/src/studio5/outline.rs`.

## Commands

All positions are document pixels. `d` is SVG path data. `points` is a list of `[x, y]` values.

### Paths

| Id | Parameters | Result |
|---|---|---|
| `paths.new` | `name`, `d` or `points`, `closed` | Index of the new path |
| `paths.set` | `d` or `points`, `closed` | Changes the active path |
| `paths.list`, `paths.info` | none | Names, boxes, length, area, points |
| `paths.select` | `index` or `name` | The active path |
| `paths.rename`, `paths.save` | `name` | The new name |
| `paths.duplicate`, `paths.delete` | `index` (delete only) | The paths that remain |
| `paths.toggleClosed`, `paths.reverse`, `paths.join` | none | The changed path |
| `paths.simplify` | `tolerance` 0.01 to 1000 (1), `cornerAngle` 0 to 180 (20) | Number of points |
| `paths.offset` | `distance` -2000 to 2000 (5), `join` | The changed path |
| `paths.strokeToPath` | `width` (3), `cap`, `join`, `align`, `miterLimit` (10), `dashes`, `dashOffset`, `profile`, `arrowStart`, `arrowEnd` | A closed path |
| `paths.transform` | `dx`, `dy`, `scaleX`, `scaleY` in %, `angle`, or `matrix` with 6 numbers | The changed path |
| `paths.mergeComponents`, `paths.divide` | none | United path, or one path for each area |
| `paths.boolean` | `op` unite, subtract, intersect, exclude; `a` (0), `b` (1), `output` selection or path | The result |
| `paths.addPoint` | `x`, `y` | The new point |
| `paths.deletePoint` | `subpath`, `anchor` | The changed path |
| `paths.convertPoint` | `subpath`, `anchor`, `kind` corner or smooth | The changed path |
| `paths.freeform` | `points`, `tolerance` 0.1 to 50 (2), `closed`, `curvature` | A work path |
| `paths.makeWorkPath` | `tolerance` 0.1 to 20 (1) | A path from the selection |
| `paths.makeSelection` | `feather` 0 to 1000 (0), `operation` new, add, subtract, intersect; `antiAlias` (true) | The selection |
| `paths.fill` | `opacity` (100), `feather` (0), `mode` (normal), `color` | Changed pixels |
| `paths.stroke` | `radius` (3) or `width`, `tool` brush or pencil, `opacity`, `mode`, `color`, and the stroke parameters above | Changed pixels |
| `paths.clippingPath` | `name`, or `none` | The clipping path |

### Vector masks

| Id | Parameters |
|---|---|
| `layer.vectorMask.fromPath`, `.revealAll`, `.hideAll`, `.delete`, `.rasterize`, `.toPath` | none |
| `layer.vectorMask.properties` | `density` 0 to 100 (100), `feather` 0 to 1000 (0), `inverted`, `enabled`, `linked` |

### Shapes, trace and files

| Id | Parameters |
|---|---|
| `layer.shape.rectangle` | `x`, `y`, `w` (200), `h` (150), `radius` or `radii` with 4 numbers |
| `layer.shape.ellipse`, `layer.shape.triangle` | `x`, `y`, `w`, `h`; `radius` for the triangle |
| `layer.shape.polygon`, `layer.shape.star` | `cx`, `cy` (100), `radius` (80), `sides`, `cornerRadius`, `rotation`; star: `ratio` in % (45), `smoothIndents` |
| `layer.shape.line`, `layer.shape.arrow` | `x0`, `y0`, `x1`, `y1`, `width` (4), `arrowStart`, `arrowEnd` |
| `layer.shape.custom` | `name` (Heart), `x`, `y`, `w`, `h` |
| `layer.shape.library`, `.fromPath`, `.info`, `.outlineStroke` | none |
| `layer.shape.define` | `name` |
| `layer.shape.update` | `item`, `op`, and the parameters of the shape |
| `layer.shape.setFill` | `color` or `none`, or `gradient`, or `pattern` with `patternScale` |
| `layer.shape.setStroke` | `width`, `color`, and the stroke parameters |
| `layer.shape.transform` | The same as `paths.transform` |
| `layer.shape.combine` | `op`, `layers` |
| `layer.shape.convertToPath` | `addToPaths` |
| `image.imageTrace` | `colors` 1 to 64 (6), `detail` (60), `corners` (50), `noise` (12), `method` overlapping or abutting, `ignoreWhite`, `output` layers or svg, `path` |
| `file.placeSvg` | `path` |
| `file.export.exportSvg` | `path`, `precision` 0 to 8 (3), `minify` |

The commands that add a shape also read `color`, `fill`, `stroke`, `gradient` and `layerName`.

## Session state

`State` has the paths, the clipping path, the shape layers and the vector masks by layer id, and the
user shapes. `session.paths` stays the list that the pen tool edits: each command reads it first and
writes it at the end. A path that did not change keeps its exact points and all its subpaths.

A shape layer is a raster layer with data in `State`. Thus each compositor draws it. A command that
fails restores the document, the history, the masks and the `dirty` flag.

The shape tool of the window makes simple shapes (`ShapeStyle` of the base engine). `vector::simple` gives each simple
shape its vector form. So all areas draw it with smooth edges, and the PSD and SVG files contain an editable shape. All
commands of the group `layer.shape` accept a simple shape. A command that changes it makes a complete vector shape. A
line has its direction in the field `sides`: 1 goes up to the right, 2 is horizontal, 3 is vertical, and all other
numbers go down to the right.

## File formats

The project chunk is `state.json`. Pixels of patterns are base64 text.

SVG export writes groups, live rectangles and ellipses, paths, gradients, patterns, text as outlines,
pixel layers as PNG, opacity, blend modes, layer masks and vector masks. A layer that needs the pixels
below it (adjustment, clipped layer, blend mode without a CSS name) becomes one image with all layers
below it, and the command gives a warning. A layer with effects becomes an image.

SVG import reads paths, basic shapes, `use`, `symbol`, nested `svg`, `viewBox`, units, transforms, style
rules, gradients, patterns, clip paths, masks, text with the fonts of the program, and `data:` images.
The XML reader has limits (64 MB, 300 000 elements, 200 levels) and never reads external entities.

## Checks

The Boolean engine was compared with a pixel reference: 3000 pairs of random shapes with 4 operations
each. The largest permitted difference was 0.002 of a pixel, and all pairs passed.

The commands, the image trace, the pen tools and SVG have tests in the source. The result is in
the [test report](../TEST_REPORT.md). No other program checked the SVG files yet.

## Performance

The stroke of a text with 55 contours and 362 points, on the computer of the [test report](../TEST_REPORT.md):

| Width | Pieces | Drawing | Union to one path |
|---|---:|---:|---:|
| 1 px | 1,995 | 0.05 s | 0.13 s |
| 3 px | 5,406 | 0.13 s | 0.15 s |
| 12 px | 18,898 | 0.4 s | 0.36 s |

## Limits

- Import flattens groups. The opacity of a group applies to each layer in it.
- Import ignores filters, markers, the focus point of a radial gradient, `textPath`, and style
  selectors with combinators or pseudo classes. It gives a warning.
- Export writes text as outlines, not as `text` elements.
- Export writes no layer effects as SVG filters.
- An edit of the pixels of a shape layer is lost at the next change of the shape.
