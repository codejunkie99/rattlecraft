# Deep color: 16-bit and 32-bit documents, and color modes

## Purpose

This area stores pixels with more than 8 bits per channel. It also stores the native channels of
CMYK, Lab, grayscale, duotone, indexed, bitmap and multichannel documents. The source code is in
`rust-engine/src/studio5/deep/`.

An 8-bit or 16-bit document stores encoded sRGB values. A 32-bit document stores linear light. The
range 0..1 is black to white, and a 32-bit document can contain larger values.

## Commands

All parameters are optional. `flatten` (bool, default false) changes the document into one layer
before the conversion. Without `flatten`, each pixel layer changes, and the colors of fills, shapes,
effects and type also change.

### Mode and depth

| Id | Parameters | Result |
|---|---|---|
| `image.mode.rgb`, `image.mode.cmyk`, `image.mode.lab`, `image.mode.multichannel` | `flatten` | `mode`, `layers`, `channels`, `flattened` |
| `image.mode.grayscale` | `method`: luminance (default), luma, average, lightness; `flatten` | `mode`, `method`, `layers`, `flattened` |
| `image.mode.indexed` | `palette`: adaptive (default), exact, web, uniform, custom; `colors` 2..256 (256); `method`: kMeans (default), medianCut; `forced`: none (default), blackWhite, primaries; `dither`: diffusion (default), none, pattern, noise; `ditherAmount` 0..100 (75); `preserveExact` (true); `transparency` (true); `blendMatte` (false); `matte` (white); `paletteFile` (.act); `customColors` (list of colors); `flatten` | `mode`, `palette` (number of colors), `transparency`, `layers`, `flattened` |
| `image.mode.colorTable` | `index` -1..255 (-1); `color`; `colors` (list); `loadFile` (.act); `saveFile` (.act) | `colors`, `palette`, `changed`, `path` |
| `image.mode.bitmap` | `method`: diffusion (default), threshold, pattern, halftone; `level` 0..255 (128); `frequency` 1..999 lines per inch (53); `angle` -180..180 (45); `shape`: round (default), diamond, ellipse, line, square, cross; `outputPpi` 0..9999 (0 = document); `flatten` | `mode`, `method`, `layers`, `flattened`, `w`, `h`, `ppi` |
| `image.mode.duotone` | `type`: monotone, duotone (default), tritone, quadtone; `ink1`..`ink4` (color); `ink1Midtone`..`ink4Midtone` 0..100 (50); `inks` (list, see below); `flatten` | `mode`, `inks`, `layers`, `flattened` |
| `image.mode.8BitsPerChannel`, `image.mode.16BitsPerChannel` | The toning parameters; `dither` (false, only for 8 bits); `flatten` | `depth`, `changed`, `layers`, `flattened` |
| `image.mode.32BitsPerChannel` | `flatten` | `depth`, `changed`, `layers`, `flattened` |
| `image.mode.hdrToning` | The toning parameters; `flatten` | `method`, `depth`, `layers`, `flattened` |

The toning parameters are: `method`: exposure (default), highlight, equalize, local; `exposure`
-20..20 stops (0); `gamma` 0.1..9.99 (1); `radius` 1..500 pixels (64); `strength` 0.1..4 (0.5);
`detail` -100..300 % (0); `shadow`, `highlight` and `saturation` -100..100 % (0). The last six
parameters are only for `local`. The depth commands use them only for a change from 32 bits to 8 or
16 bits.

`inks` is a list of 1 to 4 objects: `{"name": "Black", "color": "#000000", "curve": [[0, 0], [50, 40],
[100, 100]]}`. A curve has pairs of input and output ink in percent.

A document that already has the requested depth does not change, and the result is `changed: false`.
Indexed and bitmap documents always have 8 bits.

### Edits on float pixels

These commands change the active layer. They obey the locks and the selection, and each command makes
one undo step. The result has `layer`, `changedPixels`, `w`, `h`, `x`, `y` and `mode`.

| Id | Parameters |
|---|---|
| `image.deep.brightnessContrast` | `brightness` -255..255 (0); `contrast` -100..100 % (0) |
| `image.deep.levels` | `channel`: rgb (default), red, green, blue; `inBlack` 0..254 (0); `gamma` 0.01..9.99 (1); `inWhite` 1..255 (255); `outBlack` 0..255 (0); `outWhite` 0..255 (255) |
| `image.deep.curves` | `channel`; `black` (0), `shadows` (64), `midtones` (128), `highlights` (192), `white` (255), each 0..255; or `points`: 2 to 64 pairs `[input, output]` |
| `image.deep.exposure` | `exposure` -20..20 stops (0); `offset` -0.5..0.5 (0); `gamma` 0.01..9.99 (1) |
| `filter.deep.gaussianBlur` | `radius` 0.1..1000 (2), the standard deviation |
| `filter.deep.boxBlur` | `radius` 1..2000 (4) |
| `filter.deep.unsharpMask` | `amount` 1..500 % (100); `radius` 0.1..1000 (1); `threshold` 0..255 (0) |
| `filter.deep.addNoise` | `amount` 0..400 % (5); `distribution`: uniform (default), gaussian; `monochromatic` (false); `seed` 0..1000000 (0) |
| `edit.deep.gradientFill` | `style`: linear (default), radial, angle, reflected, diamond; `startColor` (black); `endColor` (white); `angle` -360..360 (0); `scale` 1..1000 % (100); `opacity` 0..100 % (100); `reverse` (false); `start` and `end` (points `[x, y]`); `stops`: 2 to 256 objects with `pos` 0..1, `color`, `opacity` 0..1. The result also has `style` and `stops`. |
| `layer.deep.resize` | `scaleX`, `scaleY` 0.1..10000 % (100); `width`, `height` 0..16384 (0 = use percent); `filter`: nearest, bilinear, bicubic (default), mitchell, lanczos |
| `layer.deep.rotate` | `angle` -360..360, clockwise (90); `filter` |

### Statistics and color samplers

| Id | Parameters | Result |
|---|---|---|
| `image.deep.statistics` | `source`: document (default), layer; `bins` 256..65536 (256) | `pixels`, `depth`, `mode`, `channels`: list with `name`, `min`, `max`, `mean`, `stdDev`, `median`, `clippedLowPercent`, `clippedHighPercent`, `histogram` |
| `image.deep.sampleColor` | `x`, `y` (center of the document); `size` 1..101 (1); `source` | `rgb`, `rgb16`, `hex`, `hsb`, `lab`, `cmyk`, `linear`, `alpha` |
| `image.deep.addSampler` | The same as `sampleColor` | The same, and `index` |
| `image.deep.clearSamplers` | `index` 0..10 (0 = all) | `removed`, `samplers` |

## Session state

All functions are in `studio5::deep`.

| Function or field | Use |
|---|---|
| `resolve(&session, layer_id) -> Option<DeepBuffer>` | The float pixels of a layer, with the changes of 8-bit commands. `None` in an 8-bit document, and for a layer without pixels. |
| `store(&mut session, layer_id, DeepBuffer) -> Result` | Replaces the pixels of a layer and its 8-bit copy. Call `push_history` before it. |
| `resolve_native`, `store_native` | The same for the native channels (`NativeBuffer`). `None` in an RGB document. |
| `sync(&mut session) -> Result` | Stores the current version of all layers. Call it after a command that changed `Layer.pixels`, and after undo and redo. |
| `edit_active(session, label, Domain, f)` | Runs a filter on the active layer, with locks, selection and undo. |
| `adjust_active(session, label, &dyn PixelAdjustment)` | Runs a color adjustment on the active layer in float. |
| `flat_pixels`, `flat_native` | The flattened document, as float RGBA or as native channels. |
| `conform(&session, &mut Surface)` | Brings an 8-bit image into the colors of the mode. |
| `mode_of`, `depth_of`, `space_of`, `inks_of`, `palette_of` | The mode, the depth, the channels, the inks and the color table. |
| `badge(&session) -> String` | The text for the status line, for example `CMYK/16`. |
| `channel_names(&session) -> Vec<String>` | The names of the native channels. |
| `NativeBuffer::plane_u8`, `plane_u16` | One channel for the channels panel and for the PSD writer. |
| `info::statistics`, `info::sample_color` | The data for the histogram and the info panel. |
| `State.samplers` | The color samplers of the document. |
| `State.layers` | The stored float pixels. Read them with `resolve`. |

### Synchronization

Many commands change only the 8-bit copy. The state keeps the 8-bit image that belongs to each deep
buffer. When the current 8-bit image is equal, `resolve` returns the stored buffer. When it is
different, only the changed pixels get new float values:

- For a turned, moved or cropped image, the function finds the geometry and moves the float pixels.
- For a tone change of the complete layer, it finds the curve and applies it to the float values.
- For all other changes, it adds the difference, and paint gets the exact paint color.

A layer that has exactly 8-bit values has no entry in `State.layers`.

### Color conversions

Lab uses D50 with the Bradford adaptation. CMYK uses the ICC transforms of the `color` area in both
directions: the document profile, the press profile, the intent and the black point compensation of the
color settings. `color::to_press_cmyk` (separations, PSD) and the soft proof use the same data, so all of
them give the same inks. `native::Press` is the only connection to these transforms. The info panel gets
the inks of an RGB color from `native::ink_of`.

A native value changes only when the color of its pixel changes, so repeated conversions do not add errors
to pixels without a change. This is also true for the float pixels that a paint tool or a duplicate of a layer
puts into `State.layers`. A press profile shows one color with many combinations of inks, and its tables
are not exact inverse functions. For this reason, a conversion from CMYK to RGB or Lab keeps the inks of
each layer in the state. When the document becomes CMYK again with the same profiles and settings, each
pixel with an unchanged color gets its old inks. All other pixels get new inks from the press profile. A
conversion with `flatten` or a change of the depth in between does not use the old inks.

## File formats

A file opens in its own mode and depth. The parameters go into the parameters of the save command.

| Format | Read | Write | Parameters |
|---|---|---|---|
| PNG | 16 bits: gray, RGB, alpha, resolution | 1, 2, 4, 8 and 16 bits: gray, RGB, indexed, bitmap, alpha, resolution | `bits`: 8, 16 |
| TIFF | 1, 2, 4, 8, 12, 16, 32 and 64-bit integers; 16, 24, 32 and 64-bit float; gray, RGB, palette, CMYK, Lab; strips and tiles; none, LZW, Deflate, PackBits; predictor 2 and 3; both byte orders; BigTIFF; planes; extra samples; orientation; resolution | 8 and 16-bit integers, 32-bit float; the same color modes, compression methods and byte orders | `compression`: lzw (default), none, deflate, packbits; `predictor` (true); `byteOrder`: little (default), big; `tileSize` 0..4096, a multiple of 16 (0 = strips); `planar` (false); `bits`: 8, 16, 32 |
| Radiance HDR | RGBE and XYZE, old and new run lengths, all orientations | RGBE with run lengths | |
| PFM | Color and gray, both byte orders | Color and gray | |
| PNM and PAM | P1 to P7 for bitmaps and for more than 8 bits | PBM, PGM, PPM, PAM | `bits`: 8, 16 |
| OpenEXR | Half, float and integer; scan lines and tiles; none, RLE, ZIPS, ZIP, PIZ; the first color part of a file with parts; data and display window; chromaticities; luminance and chroma | Half and float; none, RLE, ZIPS, ZIP, PIZ; scan lines and tiles | `pixelType`: half (default), float; `compression`: zip (default), none, rle, zips, piz; `tileSize` (0 = scan lines) |

The base decoders open 8-bit PNG and PNM files, and TIFF files with JPEG, fax or YCbCr data. A
floating point TIFF file contains linear light. Formats without transparency put the image on white.
When one plain layer gives the complete image, the file contains the exact values of this layer. In
a document with more than 8 bits and more than one visible layer, the float values of the image and of the layer
must be equal.

The project file stores the float pixels, the native channels, the mode, the inks, the color table
and the color samplers in the chunks `mode`, `layer/<id>`, `native/<id>` and `copy/<id>`.

## Checks

| Check | Result |
|---|---|
| First test run of the merged engine | Three tests of this area failed. The conversion from CMYK to RGB and the info panel used a simple ink formula, but the conversion to CMYK used the ICC press profile. The code is changed. The tests did not run after the change. |
| Recursive Gaussian filter against the exact kernel (Python) | The largest error of the three-term approximation is 1.94e-6. |
| Files against Pillow, ImageMagick and ffmpeg | Not done. The ignored test `exchange_files_with_other_programs` writes the files for this check. |

## Performance

Not measured.

## Limits

- The project file does not contain the inks that a conversion from CMYK to RGB or Lab keeps. After a
  new start, the conversion back to CMYK uses only the press profile.
- Each side of an image has 16384 pixels at most.
- OpenEXR files with PXR24, B44 or DWA compression and with deep data do not open.
- TIFF files with signed integers do not open, except Lab. A file with several images opens the first image.
- A PFM file opens without its scale factor, and an HDR file without its `EXPOSURE` value.
- 32-bit integer TIFF files become 16-bit documents.
- A Lab document changes into multichannel through RGB, and gives cyan, magenta and yellow.
- The methods highlight, equalize and local measure each layer separately, unless `flatten` is true.
- The history of the session must restore the state of this area. Until then, call `restore_from` with
  the state from before the command, and then `sync`.
