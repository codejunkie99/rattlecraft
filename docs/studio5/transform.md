# Transform

## Purpose

This area changes the geometry of layers and documents. It has three parts:

- A library that changes the size of images and applies matrices to images.
- Free Transform for layers, selected pixels, masks, paths and the selection outline.
- Commands for the document: Image Size, Canvas Size, Image Rotation, Crop, Trim.

A command for the document moves all data of the document: layers, masks, vector masks,
selection, channels, paths, guides, type data, layer styles, smart objects, slices and timeline
offsets.

## Commands

All parameters have a default value, unless the table shows "required". Positions and lengths are
in pixels. A positive angle turns clockwise. The y axis points down.

### Free Transform

| Id | Parameters (range, default) | Result |
| --- | --- | --- |
| `edit.freeTransform` | `tx`, `ty` (-32768 to 32768, 0); `scaleX`, `scaleY` (-100 to 100, 1); `rotateDeg` (-360 to 360, 0); `skewXDeg`, `skewYDeg` (-89 to 89, 0); `flipH`, `flipV` (false); `reference` (`layer`); `target` (`auto`); `method` (`automatic`); `copy` (false) | The new box |
| `edit.transform.scale` | `scaleX`, `scaleY` (-100 to 100, 1); `reference` (`center`); `target`; `method`; `copy` | The new box |
| `edit.transform.rotate` | `angle` (-360 to 360, 0); `reference`; `target`; `method`; `copy` | The new box |
| `edit.transform.skew` | `horizontal`, `vertical` (-89 to 89, 0); `reference`; `target`; `method`; `copy` | The new box |
| `edit.transform.distort` | `topLeftX`, `topLeftY`, `topRightX`, `topRightY`, `bottomRightX`, `bottomRightY`, `bottomLeftX`, `bottomLeftY` (-32768 to 32768, 0), or `corners`; `target`; `method`; `copy` | The new box |
| `edit.transform.perspective` | `horizontal`, `vertical` (-99 to 99 percent, 0); `target`; `method`; `copy` | The new box |
| `edit.transform.rotate180`, `.rotate90CW`, `.rotate90CCW`, `.flipHorizontal`, `.flipVertical` | `reference`; `target`; `copy` | The new box |
| `edit.transform.again`, `edit.transform.againCopy` | none | The new box |
| `edit.transform.toggleMaskLink` | none | `layer`, `linked` |
| `edit.contentAwareScale` | `widthPct` (1 to 400, 80); `heightPct` (1 to 400, 100); `amount` (0 to 100 percent, 100); `protectChannel` (name or number of an alpha channel); `protectSkin` (false); `protectSelection` (true) | `width`, `height`, `x`, `y`, `protected` |

All commands of this table that have `target` also read `layerIds`, a list of layer ids. `layers` is
a second name. Without a list, a command uses the selected layers, or else the active layer. The
command adds all layers that are linked with these layers. All layers have one common box, and the
command makes one undo step.

The align commands (`layer.align`, `layer.distribute` and the other commands of the layout area) also
read `layerIds`. There, one layer alone stands for all layers that are linked with it. A list with
more layers changes only the layers of the list.

`edit.freeTransform` also accepts these values, which are not in the parameter list:

- `x`, `y`: the new position of the reference point.
- `w`, `h`: the new size of the box in pixels.
- `layers`: a list of layer ids.
- `corners`: four points `[[x, y], ...]` in the order top left, top right, bottom right, bottom left.
- `matrix`: nine numbers, row by row.
- `interpolation`: the old name of `method`.

Values of `target`: `auto`, `layers`, `selectedPixels`, `layerMask`, `vectorMask`, `path`,
`selectionOutline`. With `auto`, the command transforms the selected pixels if there is a
selection. If there is no selection, it transforms the layers.

Values of `reference`: `layer`, `center`, `topLeft`, `top`, `topRight`, `right`, `bottomRight`,
`bottom`, `bottomLeft`, `left`. The value `layer` is the centre of the pixel rectangle of the
layer. It is the default of `edit.freeTransform`, because old callers expect it.

Values of `method`: `automatic`, `nearest`, `bilinear`, `bicubic`, `bicubicSharper`,
`bicubicSmoother`, `mitchell`, `lanczos3`, `area`, `preserveDetails`.

The result has `changed`, `target`, `layers`, `exact`, `x`, `y`, `width`, `height` and `corners`.
`exact` is true if the command copied the pixels and did not resample them.

### Document

| Id | Parameters (range, default) | Result |
| --- | --- | --- |
| `image.imageSize` | `width`, `height` (0 to 100000, 0 = automatic); `unit` (`pixels`, `percent`, `inches`, `cm`, `mm`, `points`, `picas`); `resolution` (0 to 9999, 0 = no change); `resample` (true); `method`; `constrain` (true); `scaleStyles` (true); `noise` (0 to 100 percent, 0); `linearLight` (false) | The new size, `method`, `resampled` |
| `image.canvasSize` | `width`, `height` (-100000 to 100000, 0 = no change); `unit`; `relative` (false); `anchor` (one of 9, `center`); `extension` (`transparent`, `color`); `color` (white). The old names `ax`, `ay` (0 to 2) are valid | The new size, `offset` |
| `image.crop` | `x`, `y`, `w`, `h`; `angle` (-360 to 360, 0); `preset` (`none`); `outWidth`, `outHeight` (0 to 16384, 0); `resolution`; `deleteCropped` (true); `method` | The new size, `box` |
| `image.trim` | `basedOn` (`transparent`, `topLeftColor`, `bottomRightColor`); `tolerance` (0 to 254, 0); `top`, `bottom`, `left`, `right` (true) | The new size, `changed`, `removed` |
| `image.imageRotation.90CW`, `.90CCW`, `.180`, `.flipHorizontal`, `.flipVertical` | none | The new size |
| `image.imageRotation.arbitrary` | `angle` (-360 to 360, 0); `crop` (false); `extension`; `color`; `method`; `linearLight` (false) | The new size |
| `image.cropToSelection` | none | The new size |
| `image.perspectiveCrop` | `corners` (required); `width`, `height` (0 to 16384, 0 = automatic); `method` | The new size |
| `image.straighten` | `x1`, `y1`, `x2`, `y2` (required); `crop` (true); `method` | The new size, `angle` |
| `image.revealAll` | none | The new size |
| `image.autoCropStraighten` | `output` (`layers`, `files`); `tolerance` (1 to 200, 24); `minSize` (0.1 to 90 percent, 2); `inset` (0 to 100, 1); `method` | `count`, and `photos` with `x`, `y`, `width`, `height`, `angle` and `layer` or `path` |

If `image.crop` gets no box, it uses the bounds of the selection. If there is no selection, it uses
the canvas. The presets are `none`, `original`, `1:1`, `4:5`, `5:7`, `2:3`, `3:2`, `4:3`, `16:9`,
`9:16`, `4x5in300`, `5x7in300`, `8x10in300`, `letter300`, `a4at300`, `1920x1080` and `1080x1080`.

If the complete image has the color to remove, `image.trim` changes nothing and gives
`"ok": false`.

## Session state

The state is in `session.v5.transform`.

| Item | Use |
| --- | --- |
| `transform::resolution(session)` | The resolution in pixels per inch. Print and export must read this function |
| `transform::set_resolution(session, ppi)` | Sets the resolution, 1 to 9999 |
| `transform::print_size(session)` | Width and height in inches |
| `transform::layer_matrix(session, layer)` | The transform that the type data or the smart object data does not contain |
| `State::unlinked_masks` | Layers whose masks do not follow the pixels |
| `State::last` | The last transform |
| `State::settings` | The crop shield, the crop lines and the method for the mouse |
| `free::target_bounds` | The box of the current target |
| `free::preview` | A fast preview with a limit for its longest side. A smart object comes from its source, as in the result |
| `free::apply` | The final transform |
| `handles::TransformBox` | `handles`, `hit` and `drag` for the mouse |
| `handles::matrix` | The matrix from the first box to the current box |
| `crop::overlay_lines` | Thirds, golden ratio, golden spiral, grid, diagonal and triangle |
| `crop::Shield` | The areas outside of the crop box |

The keys of a drag are:

- Shift: a corner or a side keeps the proportions, a turn uses steps of 15 degrees, and a move stays
  on one axis.
- Alt: the reference point stays, not the opposite side.
- Control: a corner moves alone, and a side skews the box.
- Control, Alt and Shift: a corner makes a perspective.

The library is in `transform::resample` (`resize_surface`, `resize_deep`, `resize_mask`),
`transform::warp` (`transform_surface`, `transform_deep`, `transform_mask`) and `transform::matrix`
(`Mat3`).

## File formats

The area writes the chunk `geometry.json` (version 1). It has the exact resolution, the layer
transforms and the mask links. The field `Document.ppi` has the rounded resolution. If the chunk is
damaged, the area gives an error and does not change its state.

## Decisions

- A reduction makes the filter wider, so each source pixel has an effect on the result.
- The filters use premultiplied alpha, so transparent pixels do not change the color of an edge.
- A move by whole pixels, a mirror and a turn by a multiple of 90 degrees copy the pixels.
- The module `connect` gives each change to the areas that draw a layer from their own data. Smart
  objects, shape layers and type layers stay editable, also with a turn, a skew or a mirror. Each
  area changes its data one time for each command.

## Checks

These checks ran:

- The library (`matrix`, `resample`, `upscale`, `warp`): 33 tests passed and 1 test failed. The
  test that failed is `soft_textures_do_not_lose_quality`: Preserve Details was 0.79 dB below
  bicubic at 3 times the size, and the limit of the test is 0.5 dB. The algorithm changed after
  this run: now the local contrast decides between the edge-directed and the bicubic result. The
  Rust test did not run again.
- A NumPy model of the new algorithm: on the soft texture, Preserve Details is 0.05 dB, 0.09 dB and
  0.08 dB better than bicubic at 2, 3 and 4 times the size. On the image with sharp edges it has
  36.43 dB, 35.45 dB and 34.11 dB.

These checks did not run:

- The compile and the tests of `geometry`, `free`, `handles`, `crop`, `scan` and the commands, also
  the tests of the linked layers, of the smart object preview and of the protected channel.
- The comparison with Pillow.

PSNR of the Rust run above, for an image with sharp edges that was made larger:

| Method | 2 times | 3 times | 4 times |
| --- | --- | --- | --- |
| Bilinear | 31.13 dB | 30.32 dB | 29.59 dB |
| Bicubic | 32.56 dB | 31.23 dB | 30.53 dB |
| Bicubic smoother | 30.68 dB | 29.67 dB | 29.14 dB |
| Lanczos 3 | 32.98 dB | 31.55 dB | 30.81 dB |
| Preserve Details | 36.62 dB | 35.44 dB | 34.03 dB |

These numbers are from before the last change of Preserve Details.

## Performance

There are no measurements yet. The test `studio5::transform::tests::timing` measures 6000x4000 to
1920x1080 and the reverse. It is an ignored test. Run it in release:

```
cargo test --release --locked --manifest-path rust-engine/Cargo.toml --lib studio5::transform::tests::timing -- --ignored --nocapture
```

## Limits

- The longest side of an image is 16384 pixels.
- A simple shape of the old shape commands with an angle or a skew becomes a pixel layer.
- Guides do not follow a turn that is not a multiple of 90 degrees.
- A perspective transform of a path changes its points and handles. The curve between the points is
  an approximation.
- Perspective changes a shape layer or a type layer to a pixel layer.
- A copy of a type layer keeps the text, the font, the size and the color, but not the styles of
  single characters.
- The area `motion` compares the document size itself. Its positions do not follow a turn or a
  mirror that keeps the size.
- Linear light uses the sRGB curve for all documents.
- `edit.contentAwareScale` calculates with 8 bits for each channel, also in a document with 16 or
  32 bits.
- `Document` has no field for the mask link, so other areas must read `State::unlinked_masks`.
