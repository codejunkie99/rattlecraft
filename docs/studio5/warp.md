# Warp

## Purpose

This area changes the shape of an image without a fixed matrix. It contains Liquify, the puppet warp, the
perspective warp, the warp grids and the 15 named warp styles.

The code is in `rust-engine/src/studio5/warp/`.

| File | Content |
|---|---|
| `geom.rs` | Points, pixel rectangles, projective matrices |
| `sampler.rs` | Bicubic sampling with premultiplied alpha, for 8-bit pixels, deep pixels and masks |
| `field.rs` | The displacement field: interpolation, composition, inverse, bounds, compact file form |
| `raster.rs` | Drawing of an image through a triangle mesh |
| `apply.rs` | Lock checks, selection, layer mask, layer size and undo |
| `liquify.rs` | The Liquify brushes, the freeze mask and the undo steps |
| `liquify_session.rs` | The Liquify session object for the UI, and the command |
| `face.rs` | Face-aware Liquify with landmark points, and the command |
| `styles.rs` | The 15 named warp styles |
| `patch.rs` | Bezier warp grids, and the command |
| `perspective.rs` | Perspective warp with one or more quads, and the command |
| `puppet.rs` | Puppet warp, and the command |

## Commands

All commands change the active layer. Each command makes one undo step. All positions are in document pixels.
The position (0, 0) is the upper left corner of the document, and y points down.

All commands accept these parameters:

| Parameter | Range | Default | Function |
|---|---|---|---|
| `linkMask` | true, false | true | The layer mask gets the same warp. |
| `rasterize` | true, false | false | Converts a text layer to pixels. Without it, a text layer gives an error. |

All commands return `layer`, `x`, `y`, `w`, `h` (the new area of the layer), `maskWarped`, `selectionWarped` and
`rasterized`.

| Command | Parameters | More results |
|---|---|---|
| `filter.liquify` | `strokes` (list), `mesh` (base64 text or `"last"`), `meshPath` (file), `saveMesh` (file), `pinEdges` (default true), `reconstruct` (0 to 100 percent, default 0), `freeze` (`none`, `selection`, `layerMask`, `transparency`; default `none`), `invertFreeze` (default false) | `strokes`, `maxDisplacement`, `meshPath` |
| `filter.faceLiquify` | `landmarks` (68 points), and from -100 to 100 with the default 0: `eyeSize`, `eyeHeight`, `eyeWidth`, `eyeTilt`, `eyeDistance`, `noseHeight`, `noseWidth`, `smile`, `upperLip`, `lowerLip`, `mouthWidth`, `mouthHeight`, `forehead`, `chinHeight`, `jawline`, `faceWidth` | `maxDisplacement` |
| `edit.warpCage` | `style` (15 names or `custom`, default `arc`), `bend` (-100 to 100, default 50), `horizontal` and `vertical` (-100 to 100, default 0), `orientation` (`horizontal`, `vertical`); for `custom`: `columns` and `rows` (1 to 32, default 1), `splitsX`, `splitsY`, `points`, `moves` | `style`, `bounds`, `triangles` |
| `edit.perspectiveWarp` | `quads` (list) or `corners` (old form), `straighten` (`none`, `vertical`, `horizontal`, `both`; default `none`) | `quads` |
| `edit.puppetWarp` | `pins` (list), `mode` (`rigid`, `normal`, `distort`; default `normal`), `density` (`fewer`, `normal`, `more`; default `normal`), `expansion` (0 to 500 px, default 2) | `nodes`, `pins`, `pinError`, `lastChange` |

`filter.liquify` needs `strokes`, `mesh` or `meshPath`. `filter.faceLiquify` needs `landmarks`. `edit.perspectiveWarp` needs `quads` or `corners`.
`edit.puppetWarp` needs `pins`. Without them the command returns an error that names the parameter.
`edit.warpCage` without parameters makes an arc with a bend of 50 percent.

### Strokes

```json
{"strokes": [
  {"tool": "forwardWarp", "size": 200, "density": 50, "pressure": 100, "rate": 80,
   "points": [[400, 300], [440, 310], [480, 330, 0.5]]},
  {"tool": "twirlClockwise", "size": 160, "ticks": 18, "points": [[900, 500]]}
]}
```

- `tool`: `forwardWarp` (default), `reconstruct`, `smooth`, `twirlClockwise`, `twirlCounterclockwise`, `pucker`,
  `bloat`, `pushLeft`, `pushRight`, `freezeMask`, `thawMask`.
- `size`: the diameter of the brush, 1 to 15000 px. The default is 100.
- `density`: 0 to 100. The default is 50. A larger value moves the full strength nearer to the edge of the brush.
- `pressure`: 1 to 100. The default is 100. It is the strength while the pointer moves.
- `rate`: 0 to 100. The default is 80. It is the strength of one time step while the pointer does not move.
- `ticks`: 1 to 10000. The default is 1. It is the number of time steps at the first point.
- `points`: `[x, y]` or `[x, y, pressure]`. The pen pressure is from 0 to 1.

One time step at a rate of 100 turns the image by 5 degrees (twirl) or scales it by 5 percent (pucker, bloat).
The command stops with an error at more than 10000 strokes, 1000000 points or 100000000000 calculated nodes.

`reconstruct` removes this part of the distortion after all strokes. It does not change frozen areas. `freeze` sets
the freeze mask before the first stroke. White is frozen.

### Face landmarks

This area has no face detector. The caller must give the 68 points of the face as `[[x, y], ...]`:

| Points | Part of the face |
|---|---|
| 0 to 16 | The jaw, from the left ear over the chin to the right ear |
| 17 to 26 | The eyebrows |
| 27 to 35 | The nose: the bridge (27 to 30), then the base (31 to 35) |
| 36 to 41, 42 to 47 | The left eye and the right eye |
| 48 to 59, 60 to 67 | The outer lips and the inner lips |

Left and right are the sides of the image. The scheme has no points on the forehead, so the command estimates them
from the eyes and the chin. `face::targets` gives the new positions of the points, and `face::face_field` gives the
displacement field without a document. One command changes one face.

### Warp grid

A grid with `c` columns and `r` rows has `3c + 1` by `3r + 1` control points. `points` contains all points, row by
row. `moves` changes single points: `[{"column": 0, "row": 0, "x": 70, "y": 40}]`. A point on the surface moves its
handles too. `splitsX` and `splitsY` contain the positions of the inner grid lines from 0 to 1. They replace
`columns` and `rows`. The box of the grid is the box around the visible pixels, or around the selected pixels.

### Quads

```json
{"quads": [{"src": [[20, 40], [100, 10], [100, 150], [20, 120]], "dst": [[20, 20], [100, 10], [104, 150], [20, 140]]}],
 "straighten": "both"}
```

The corners have the order upper left, upper right, lower right, lower left. A quad must be convex. Without `dst`, the
quad starts without a change. This is useful together with `straighten`. Corners of different quads with a distance
below 0.5 px are one common corner. They must have the same `dst`.

`corners` is the form of the previous version: four positions from 0 to 1 for the corners of the document.

`straighten` works on `dst`. `vertical` gives the left and right sides one x position. `horizontal` gives the upper
and lower sides one y position. Sides that form one line through common corners stay one line.

### Pins

```json
{"pins": [{"x": 30, "y": 60}, {"x": 120, "y": 60, "toX": 120, "toY": 30, "rotate": 15, "depth": 1}]}
```

`toX` and `toY` are the new position. The default is no movement. `rotate` is `"auto"` (default) or an angle in degrees,
clockwise. `depth` gives the order where the image lies on itself: a larger depth is above. The limit is 500 pins.

### Selection, mask and layer size

- Liquify shows the warped image only inside the selection. The layer mask gets the same limit.
- The other commands move the selected pixels and the selection. The layer mask then does not change.
- The layer becomes larger where the content needs it. It never becomes smaller. A side has at most 16384 px.
- With locked transparent pixels, the alpha values and the layer size do not change.
- A locked layer gives an error. A locked position gives an error for all commands but Liquify.
- In a document with 16 or 32 bits, the warp changes the float pixels of the layer (`deep::resolve`), and the 8-bit
  image comes from the result (`deep::store`). This includes a layer that has only 8-bit values before the command.

## Session state

`session.v5.warp.last_mesh` is the mesh of the last Liquify command. It stays when another document opens, and undo
does not change it. The parameter `"mesh": "last"` uses it.

### Functions for the UI

`warp::liquify_session::LiquifySession` is the interactive Liquify. The UI owns this object. The document changes
only in `commit`. Drop the object to cancel.

| Function | Result |
|---|---|
| `begin(&StudioSession)` | The object, or an error for a locked layer |
| `begin_stroke(tool, brush, point, pressure)`, `stroke_to(point, pressure)`, `stroke_hold()`, `end_stroke()`, `cancel_stroke()` | The changed area of the preview |
| `preview()` | The warped layer. It covers the document and the layer |
| `undo()`, `redo()`, `reconstruct(percent)`, `restore_all()` | The changed area |
| `set_pin_edges(bool)` | |
| `freeze_from(&session, source, operation)`, `freeze_all()`, `thaw_all()`, `invert_freeze()` | The changed area |
| `freeze_image(region)` | The freeze mask with 8 bits. 255 is frozen |
| `mesh_lines(spacing)` | The lines of the mesh as lists of points |
| `mesh_bytes()`, `load_mesh(bytes)` | The mesh file |
| `to_params()` | The parameters of `filter.liquify` for a recorded action |
| `commit(&mut session)` | The result of the command |

Call `stroke_hold` about 30 times per second while the button is down and the pointer does not move.
`liquify::Tool::ALL` contains the tools with their names and labels.

Other public functions:

- `styles::WarpStyle::map(lo, hi, point)` maps one point, and `styles::WarpStyle::outline(bounds, outline)` bends an
  `Outline`. The typography and vector areas can use them.
- `styles::warp_outline(outline, piece, function)` bends an outline with any function.
- `patch::WarpGrid`: `new`, `uniform`, `from_style`, `eval`, `points`, `set_points`, `move_point`, `split_column`,
  `split_row`, `mesh`.
- `perspective::Layout`: `new`, `straighten`, `maps`. `perspective::QuadMap::apply` maps one point.
- `puppet::PuppetMesh::new`, `outline`, and `puppet::Puppet`: `new`, `relax(mode, steps)`, `lines`, `apply`, `render_mesh`.
- `apply::Warp`: `bounds` and `render`. `Field` and `raster::Mesh` implement it. A smart filter can draw a warp with it
  without a document.

## File formats

### Mesh file (`.rcwf`)

All numbers are little-endian.

| Offset | Size | Content |
|---|---|---|
| 0 | 4 | `RCWF` |
| 4 | 1 | Version: 1 |
| 5 | 1 | Pinned sides: 1 left, 2 top, 4 right, 8 bottom |
| 6 | 2 | Distance between two nodes in pixels |
| 8 | 8 | x and y of the first pixel, signed |
| 16 | 8 | Width and height in pixels |
| 24 | 4 | CRC-32 of the bytes 0 to 23 and of the data |
| 28 | | Deflate data |

The deflate data contains all x displacements, then all y displacements. One unit is 1/256 px. Each value is the
difference from `left + up - upper left`, as a zigzag number with 7 bits in each byte.

A displacement field gives the source position for an output position: `source = position + displacement`. Before the
file is written, the engine uses a larger distance between nodes if the error stays below 1/16 px.

A mesh from a document with another size is scaled to the active layer and the document.

## Checks

The complete test run of the merged engine includes all tests of this area. The result is in the
[test report](../TEST_REPORT.md). The time measurement did
not run. The first complete run found these errors, which are corrected:

- The failed test was `a_small_layer_grows_only_where_the_content_goes`. It put float pixels into an 8-bit document, and
  such a document does not keep them. The test now uses a 16-bit document.
- The same check showed a fault in the code: a layer of a 16-bit or 32-bit document without its own float pixels got only
  8-bit results. `apply.rs` now uses `deep::resolve` and `deep::store`.

An earlier run of the area had 7 failures:

| Failed test | Cause | Correction |
|---|---|---|
| `a_fixed_rotation_turns_the_image_around_the_pin`, `parts_without_a_pin_do_not_move` | With one pin, the first estimate used the direction of a rounding error as the rotation | The estimate ignores a sum that contains only rounding errors |
| `a_fast_long_stroke_does_not_fold_the_image` | The bicubic curve went past the nodes in front of a long stroke | The brush step limits the value to the four nodes around it, plus 0.02 px |
| `a_grid_can_start_from_a_style` | The derivative at the edge used points outside the box, and the distortion moved a fold line of some styles into the box | One-sided derivatives, and windows from the position before the distortion |
| `a_deformed_mesh_has_no_holes_and_no_seams`, `the_deformed_image_has_no_holes_and_the_depth_gives_the_order` | The test examined pixels outside the image shape | The first test uses the exact inner area. The second test examines all columns |
| `a_small_layer_grows_only_where_the_content_goes` | The test did not allow the soft row of pixels that the filter makes at a shear | The test allows one row on each side with alpha below 64 |

Separate models in NumPy calculate the same formulas without the engine:

| Check | Result |
|---|---|
| Forward warp, 200 px way, 80 px brush, density 100: smallest distance between the sources of two neighbors | -3.21 px without the limit, 0.0087 px with the limit |
| The same brush with a 40 px way, in two dimensions: smallest area of a pixel in the source | 0.049 (positive, no fold) |
| Twirl by 90 degrees, 160 px brush, density 100: error at 85 percent of the radius | 0.005 px, the same with and without the limit |
| 5 x 5 patches from each of the 15 styles, box 100 x 60 px, bend 40, horizontal distortion 10 | Largest error 0.105 px |
| Face settings at -100 and 100, in 9 combinations: smallest area of a pixel in the source | 0.20 (positive, no fold) |

These models check the formulas, not the Rust code. The comparison of the command results with NumPy and Pillow did
not run, because it needs the built program.

## Performance

No time is measured. The target is 16 ms for one stroke step with a 200 px brush on 1920 x 1080 pixels. The test
`studio5::warp::tests::measure` prints the times. It runs only with `--ignored --nocapture`.

## Limits

- The face-aware Liquify has no face detector, no handles on the canvas and no freeze mask. It does not pin the edges
  of the image. It changes one face for each command.
- The puppet mesh follows the cells of a grid and not the exact contour. Parts with a distance below about one cell
  are connected.
- Puppet warp, perspective warp and warp grids have no session object. The UI uses their public functions.
- The Liquify preview has the full size of the document. A smaller preview does not exist.
- The area outside several quads is an estimate from the nearest quads. The area inside the quads is exact.
- Liquify on a smart object makes a smart filter with the mesh. The other warps give an error for a smart object.
- Vector masks do not follow a warp.
- The layers have no flag for the link of a mask, so the parameter `linkMask` replaces it.
- The mesh file does not contain the freeze mask.
- The formulas of the styles are not compared with another program.
- At a density near 100 and a way much longer than the brush, the sides of the stroke have a shear of more than one
  pixel for each pixel.
- A field with more than 8388608 nodes uses a larger distance between nodes. The undo steps of the Liquify object use
  at most 512 MB.
