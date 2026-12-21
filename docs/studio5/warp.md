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
| `edit.warpCage` | `style` (15 names or `custom`, default `arc`), `bend` (-100 to 100, default 50), `horizontal` and `vertical` (-100 to 100, default 0), `orientation` (`horizontal`, `vertical`); for `custom`: `columns` and `rows` (1 to 32, default 1), `splitsX`, `splitsY`, `points`, `moves` | `style`, `bounds`, `triangles` |
| `edit.perspectiveWarp` | `quads` (list) or `corners` (old form), `straighten` (`none`, `vertical`, `horizontal`, `both`; default `none`) | `quads` |
| `edit.puppetWarp` | `pins` (list), `mode` (`rigid`, `normal`, `distort`; default `normal`), `density` (`fewer`, `normal`, `more`; default `normal`), `expansion` (0 to 500 px, default 2) | `nodes`, `pins`, `pinError`, `lastChange` |

`filter.liquify` needs `strokes`, `mesh` or `meshPath`. `edit.perspectiveWarp` needs `quads` or `corners`.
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
- Deep pixels (`v5.deep.layers`) get the same warp as the 8-bit pixels.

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

