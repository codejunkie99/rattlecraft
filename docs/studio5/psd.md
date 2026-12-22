# PSD and PSB files

## Purpose

This area opens and saves Adobe Photoshop files (PSD and PSB). The writer keeps the bytes of each part that the user did not change.

The results of the tests are in the test report [`TEST_REPORT.md`](../TEST_REPORT.md).

## Commands

| Command | Parameters | Result |
|---|---|---|
| `file.export.exportPsd` | `path` (file, default: title of the document in the output directory), `format` (`auto`, `psd`, `psb`; default `auto`), `maximizeCompatibility` (default true), `thumbnail` (default true), `layers` (default true), `preserveOriginal` (default true) | `path`, `bytes`, `format`, `mode`, `depth`, `layers`, `groups`, `unchangedLayers`, `identical`, `warnings` |
| `file.psdInfo` | `path` (default: the original file of the document) | The header, layers, blocks and resources |
| `file.psdVerify` | `path` (default: the original file of the document) | `identical`, `firstDifference`, `opens`, `error`, `warnings` |
| `file.openPsdMerged` | `path` (mandatory) | `width`, `height`, `layers` |

The commands to open and save files use this area for `.psd` and `.psb`. If the extension does not agree with the format, `file.export.exportPsd` changes the extension.

## Session state

- `session.v5.psd.source`: the original file. `None` means that the document does not come from a PSD file.
- `session.v5.psd.adjustments`: all parameters of the adjustment layers, by layer id.
- `session.v5.psd.text`: the text of the type layers, by layer id.
- `session.v5.psd.warnings`: parts of the file that the document does not show correctly.
- `psd::export::export(session, &Options)`: writes the document.
- `psd::import::import(&File, merged_only)`: reads a file.
- `psd::describe(&File)`: the structure as JSON.

A file also sets these fields of other areas, and the export writes them back when they change:

| Field | Place in the file |
|---|---|
| `session.v5.compositor.options` | Layer blocks `knko`, `clbl`, `infx`, `tsly`, `lmgm`, `vmgm`, `brst` |
| `session.v5.compositor.masks` | Mask parameters of the layer, and the flags in `vmsk` or `vsms` |
| `session.v5.compositor.global_light` | Resources 1037 and 1049 |
| Text model of `studio5/typography` | Block `TySh`: text, runs, paragraphs, text box, transform, warp, anti-aliasing |
| `session.v5.smart` | Blocks `SoLd`, `SoLE`, `PlLd`, and the files in `lnk2`, `lnkD`, `lnk3`, `lnkE` |
| `session.v5.layout.content.artboards` | Blocks `artb`, `artd`, `abdd` |
| `session.v5.vector.shapes` | Blocks `vstk`, `vscg`, `vogk`, and the path in `vmsk` or `vsms` |
| `session.v5.formats.metadata` (only to the file) | Resources 1060 (XMP), 1058 (EXIF), 1028 (IPTC) |
| `session.v5.automate.comps` | Resource 1065, and the entry `cmls` in the layer block `shmd` |

The project file has the original file in the chunk `source.psd`.

## File formats

The model reads and writes PSD (version 1) and PSB (version 2), with 1, 8, 16 and 32 bits, and with raw, RLE, ZIP and ZIP prediction data. Each unknown block and resource keeps its bytes.

Decisions:

- A layer group is above its layers in the list. The layers have the group id in `parent_id`.
- CMYK: the profile of the file changes the inks to colors. A file without a profile uses the CMYK working space of the color settings. The export uses the press conversion of the color area. A pixel without a change keeps the samples of the file.
- The export makes a second import of the original file and compares each layer with it. Undo thus makes a layer "unchanged" again without a revision number.
- The second import also runs the code that other areas run after a file opens.
- If the color settings convert the colors when a file opens, a changed document gets no parts of the original file.
- If the document did not change, the writer gives the original bytes. Then the options have no effect.
- If the user paints on a type layer or a shape, the file has a pixel layer. This is also true for a smart object with new smart filters.
- A new type layer or smart object goes into the file as an editable layer. A new shape with solid colors goes into the file as an editable shape. A shape with a gradient or a pattern goes into the file as a pixel layer.
- A type layer keeps the pixels of the file until its text changes. A font that is not installed keeps its PostScript name.
- After a change of text, each run keeps the entries of its old run that have the same value, for example a CMYK color.
- A smart object keeps the pixels of the file until its place or its content changes. New content goes into the block `lnk2`, and the old content with the same id goes away in all blocks.
- A smart object with a new place keeps the warp and the size of the file. This is also true when the engine cannot decode the content or when the file does not have it.
- A new smart object with a missing linked file goes into the file as a pixel layer.
- A shape uses the parameters in `vogk` only for one subpath without the entry `keyShapeInvalidated`.
- `auto` selects PSB if a side is larger than 30,000 pixels or if the file is larger than 2 GB.
- A layer with damaged pixels opens as an empty layer, with a warning. The file keeps its bytes until the user changes the layer.

These rules come from measurements of files that Photoshop wrote:

- Photoshop mixes the merged image of a transparent document with white. For the color `C` and the opacity `a`, the file has `C * a + (1 - a)`. A document with 8 or 16 bits mixes encoded values. A document with 32 bits mixes linear light. The reader removes the white, and the writer adds it.
- The colors of effects and fill layers in a file with 32 bits are linear light, multiplied by 255. The reader converts them to encoded values, and the writer converts them back.
- The value "Smoothness" of a gradient (`Intr`, 0 to 4096) selects a point between straight lines and a cubic curve. Between two stops, the curve is `f(t) = -t^3 + 1.5 t^2 + 0.5 t`. The largest difference to a file of Photoshop was 0.00014. A document with 32 bits calculates the gradient in linear light.
- A gradient fill layer with the option "Align with Layer" uses the box of its mask.
- A shadow or a glow blurs the shape with a standard deviation of 0.4 of its size. The sources are shadows with a size of 2.5 and 9 pixels and a glow with a size of 40 pixels.
- A glow divides the value of the blur by the option "Range" and limits it to 1. This value goes through the contour. The gradient of the glow starts at the value 1.
- The opacity of an effect acts like Fill. In the modes Linear Dodge, Linear Burn, Color Dodge, Color Burn, Vivid Light, Linear Light and Difference, it changes the source color before the blend. The source is a bevel with Linear Dodge and Linear Burn.
- An inner bevel with the technique "Smooth" blurs the shape with a standard deviation of 0.6 of its size. The height of the relief is the size multiplied by the depth. The light is the product of the normal and the light direction. The highlight goes from the light on a flat surface to 1, and the shadow from this light to 0. The outer bevel, the emboss and the pillow emboss have no measurement.

## Checks

- Model: 24 files give the same bytes after a read and a write. The tests also read all truncations of small files and 400 damaged variants of each file, and they change PSD to PSB and back.
- ImageMagick read the 15 generated test files with the correct size, depth and color space. For one PSB file it read only the merged image. Pillow read all PSD files with 1 and 8 bits. It does not support the other files.
- Nobody opened a file of RattleCraft in Photoshop.

### Real files

The test `psd::corpus` reads the folder in `RATTLECRAFT_PSD_CORPUS` with all its folders. It opens and saves each file and compares the bytes. It also does one change and one undo, and it compares the picture with the merged image of the file. `RATTLECRAFT_PSD_REPORT` is the path of the JSON report. Without the first variable, the test does nothing.

The files are from the packages `psd` 0.3.5 (crates.io, 46 files) and `pytoshop` 1.2.1 (PyPI, 31 files). In 67 files, the metadata names Adobe Photoshop (CS3 to CC 2019, 21.1) or Photoshop Elements as the creator. The files are not in the repository.

| Check | Result |
|---|---|
| Open, and write the document again | 77 of 77 files have the same bytes |
| The command `file.save` | 77 of 77 files have the same bytes |
| One change, one undo, and write | 77 of 77 files have the same bytes |
| The changed file opens again | 77 of 77 |
| Picture of the document and merged image of Photoshop | 75 files have a merged image. 59 pictures are equal. 71 pictures have a mean difference below 0.2 of 255 levels in each channel. The largest mean difference is 1.06 levels |

The four files with the largest difference:

| File | Mean difference | Cause |
|---|---|---|
| `layer_params.psd` | 1.06, 0.86 and 0.90 levels (red, green, blue) | Glow with a gradient, stroke with a gradient |
| `layer-larger.psd` | 1.0 level in one channel | One pixel, rounding |
| `layer_comps.psd` | 0.46, 0.71 and 0.75 levels | Bevel, small strokes and gradients of effects |
| `transparentbg.psd` | 0.73 levels | The smooth edge of a shape. The edge of Photoshop differs from the exact area by 0.034 of the opacity |

The set has RGB files with 8, 16 and 32 bits and gray files with 8 and 16 bits. It has no PSB file, no file in another color mode and no adjustment layer. So these parts have no check with a real file.

## Performance

The page [Speed](../BENCHMARK.md) has the times to save and to open a PSD file with 234 MB and 20 layers.

## Limits

- If the user changes the CMYK settings of the program while a CMYK file is open, the export converts all pixels of this file again. Colors in descriptors and patterns with CMYK values use a simple formula.
- Vertical text and text on a path are only kept. The tab stops, the language and the hyphenation limits of text are only kept.
- The smart filters of a file are only kept. A warp with more than one patch, or with a named style, is only kept.
- The content of a new smart object that is a RattleCraft document stays a RattleCraft document in the file. Other programs cannot open this content.
- The guides of an artboard, slices, the grid, print data, the copyright flag and the URL are only kept.
- XMP, EXIF and IPTC data go into the file when the user changes them. Only the changed parts get new bytes. If the user removes a part, its resource goes away.
- A shape with a solid fill and a solid stroke is an editable shape. A shape without a stroke is a fill layer with a vector mask. A shape with a stroke and a gradient or a pattern keeps the pixels of the file. The parameters of a rectangle (with 4 radii) and an ellipse are read. Other shapes use their path.
- Vector masks become a separate pixel mask in the document. If the user changes such a mask, the path is lost.
- The appearance (style, opacity and blend mode) in a layer comp is not read. The comp gets the appearance of the layer in the file.
- The texture of a bevel is only kept.
- A gradient of an effect with a scale below 100 % is shorter in Photoshop. In one file, a scale of 75 % gave 69 % of the length, 60 % gave 52 %, and 50 % gave 41 %. The shapes in this file are small, so the engine does not use these numbers.
- The merged image of a document with artboards has a precision of 8 bits. All other documents write it with the precision of the document.
- The document can have up to 16,384 pixels on a side. The decoded layers can use up to 4 GB.
- The first item of a list with more than one effect is the top effect. This is an assumption.
