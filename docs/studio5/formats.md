# File formats, presets, metadata and web export

## Purpose

This area reads and writes preset files of other editors, OpenRaster files, image metadata and
files for web pages. The code is in `rust-engine/src/studio5/formats/` and
`rust-engine/src/studio5/zip.rs`.

## Commands

A parameter in *italics* is mandatory. All other parameters have a default value.

| Command | Parameters | Result |
|---|---|---|
| `file.export.exportOra` | `path` | `path`, `bytes`, `layers`, `groups`, `notes` |
| `file.export.exportPng` | `bits` (`document`, `8`, `16`), `scale`, `embedProfile`, `metadata` (`all`, `copyright`, `none`), `removeGps`, `path` | `path`, `bytes`, `format`, `width`, `height` |
| `file.export.exportJpeg` | `quality`, `scale`, `matte`, `embedProfile`, `metadata`, `removeGps`, `path` | the same |
| `file.export.exportWebp` | `scale`, `embedProfile`, `metadata`, `removeGps`, `path` | the same |
| `file.export.exportTiff` | `bits` (`document`, `8`, `16`, `32`), `compression` (`lzw`, `deflate`, `packbits`, `none`), `predictor`, `byteOrder` (`little`, `big`), `planar`, `tileSize` (a multiple of 16), `scale`, `embedProfile`, `metadata`, `removeGps`, `path` | the same |
| `file.export.exportExr` | `pixelType` (`half`, `float`), `compression` (`zip`, `zips`, `piz`, `rle`, `none`), `tileSize`, `scale`, `path` | the same |
| `file.export.exportPgm`, `file.export.exportPpm` | `bits` (`document`, `8`, `16`), `scale`, `matte`, `path` | the same |
| `presets.list` | `kind` (`swatches`, `gradients`, `patterns`), `group` | `count`, `groups` with `items` (`index`, `name`, and `color`, `css` or `width` and `height`) |
| `presets.import` | *`path`*, `group` (default: file name) | `kind`, `count`, `skipped`, `groups` |
| `presets.export` | `kind`, `path`, `group`, `index` (-1 = all), `palFormat` (`jasc`, `riff`), `patFormat` (`photoshop`, `gimp`) | `path`, `bytes`, `count`, `kind` |
| `presets.rename` | `kind`, `index` or `group`, *`name`* | `oldName`, `name` |
| `presets.delete` | `kind`, `index` or `group` | `deleted`, `count` |
| `presets.move` | `kind`, *`index`*, `to` (0), `group` | `index`, `to`, `group` |
| `presets.newGroup` | `kind`, *`name`* | `name`, `groups` |
| `presets.reset` | `kind` | `count` |
| `presets.addSwatch` | `name` (default: color value), `group` | `count`, `index`, `name`, `group` |
| `presets.applyGradient` | `index` (0), `shape` (`linear`, `radial`, `angle`, `reflected`, `diamond`), `angle` (-360 to 360, 90), `scale` (1 to 1000 %, 100), `reverse` (false), `opacity` (0 to 100 %, 100) | `index`, `name`, `shape` |
| `presets.fillPattern` | `index` (0), `scale` (1 to 1000 %, 100), `opacity` (0 to 100 %, 86.27) | `index`, `name`, `tileWidth`, `tileHeight` |
| `presets.listStyles` | none | the layer styles from ASL files |
| `presets.applyStyle` | `name` or `index`, `layer` | the name of the style and the layer |
| `presets.deleteStyle` | `name` or `index` | the number of styles |
| `presets.exportAco` | `path`, `group` | `path`, `bytes`, `count` |
| `presets.exportGrd`, `presets.exportPat` | `path`, `group`, `index` | `path`, `bytes`, `count` |
| `file.fileInfo` | `title`, `author`, `copyright`, `description`, `keywords`, `rating` (-1 to 5) | the values, `camera`, `gps`, `resolution`, `blocks` |
| `file.metadata.remove` | `what` (`all`, `gps`, `camera`) | the same as `file.fileInfo` |
| `file.export.saveForWeb` | `path`, web settings | `path`, `bytes`, `format`, `w`, `h`, `quality`, `colors` |
| `file.export.webPreview` | `variant` (0 to 3), web settings | `variant`, `bytes`, `format`, `w`, `h`, `quality`, `colors` |
| `file.export.webSlices` | `dir`, `html` (true), `autoSlices` (same as `html`), web settings | `count`, `files`, `slices`, `html`, `bytes`. Without `dir`: `ui_action` |
| `file.export.assets` | *`dir`* | `count`, `files`, `skipped` |
| `file.export.favicons` | *`dir`*, `name` (default: title) | `count`, `files`, `html` |
| `file.export.spriteSheet` | `path`, `padding` (0 to 256 px, 2), `maxWidth` (16 to 16,384 px, 2048) | `path`, `json`, `count`, `w`, `h`, `bytes` |
| `slices.list` | none | `count`, `slices` |
| `slices.add` | `x` (0), `y` (0), `w` (100), `h` (100), `name`, `url`, `target`, `alt` | `count`, `index` |
| `slices.set` | `index` (0) and the parameters of `slices.add` | `count`, `index` |
| `slices.fromLayer` | `name`, `url`, `target`, `alt` | `count`, `index` |
| `slices.divide` | `columns` (1 to 30, 2), `rows` (1 to 30, 2) | `count`, `index` |
| `slices.delete` | `index` (-1 = all) | `count`, `index` |

Web settings: `format` (`png-24`, `png-8`, `jpeg`, `gif`, `webp`), `quality` (1 to 100, 80, only
JPEG), `colors` (2 to 256, 256), `dither` (`diffusion`, `pattern`, `none`), `ditherAmount` (0 to
100 %, 100), `transparency` (true), `matte` (white), `targetBytes` (0 = off), `scale` (1 to
1600 %, 100), `resample` (`lanczos`, `bicubic`, `bilinear`, `nearest`).

All save commands for JPEG, PNG, WebP and TIFF also accept `metadata` (`all`, `copyright`,
`none`; default `all`) and `removeGps` (default false).

## Session state

The state is `session.v5.formats`:

- `library`: the preset library with `swatches`, `gradients` and `patterns`. Each one has
  `groups`, `get(index)`, `iter()` and `len()`. The library is an application setting. Undo and a
  new document do not change it.
- `styles`: the layer styles from ASL files. They are an application setting too.
- `metadata`: EXIF, XMP and IPTC data. `metadata.info()` gives the texts for the dialog.
- `slices`: the slices of the document. `web::current(session)` gives the list.
- `previews`: up to four variants with `bytes` and `pixels`.
- `open_notes`: messages about content that a reader converted or skipped.

Call `formats::library::sync(session)` one time after the start. Then the panels show the
built-in presets. The functions `swatch_thumbnail`, `gradient_thumbnail` and `pattern_thumbnail`
of the library make the preview pictures.

The project file keeps the slices and the metadata.

## File formats

| Format | Read | Write |
|---|---|---|
| OpenRaster `.ora` | yes | yes |
| ACO, ACT, ASE, GPL, PAL (JASC and RIFF) | yes | yes |
| GRD version 5, GGR | yes | yes |
| GRD version 3 | yes | no |
| PAT (Photoshop), PAT (GIMP) | yes | yes |
| Gradients as SVG and CSS | no | yes |
| EXIF, XMP and IPTC in JPEG, PNG, WebP and TIFF | yes | yes (IPTC only in JPEG and TIFF) |
| ASL (layer styles) | yes, without the blending options | no |
| CSH (custom shapes) | yes, into the shapes of the vector area | no |
| ACV, ALV, AHU, CHA | yes, as user presets of the adjustment area | no |
| CUBE, 3DL, LOOK | yes, with the reader of the adjustment area | no |
| SHC (contours) | no. The format is not public. | no |
| ICO, CUR | yes, one layer for each size | ICO: yes, in sRGB with the sizes 16 to 256 pixels |
| ICNS | yes, without pictures in JPEG 2000 | no |
| PCX, WBMP, XBM, XPM | yes | no |
| DDS with plain pixels, BC1 to BC5 and BC7 | the first picture | no |
| XCF, versions 0 to 14 | layers, groups, masks, opacity and blend modes, with 8 bits | no |
| KRA | only the merged picture | no |
| PGM | in the deep area | yes, from any document with 8 or 16 bits |
| AVIF, HEIC, JPEG 2000, JPEG XL | no. The error names the format. | no. The error names the format. |

A file without a preset that the program can read gives an error. The reader never makes a
replacement preset.

The reader applies the EXIF orientation when it opens a file with one flat layer.

A PGM file gets the luminance of each color and the tone curve of the document profile. All save
commands accept any document for a `.pgm` or `.ppm` file.

`zip::read` permits 64 MB of unpacked data, or 100 times the size of the archive if this is
more, up to 4 GB. `zip::read_all_limited` and `Archive::read_limited` take the limit from the caller.

All layers of one OpenRaster, XCF or icon file together can use 2 GB. A larger file gives an
error before the program allocates the memory. The limit does not follow the memory setting of
the preferences.

The largest size of an icon is visible, and the other sizes are hidden layers. An icon without a
picture that the program can read gives an error.

## Checks

These checks ran:

- OpenRaster and the complete test suite at commit `0c32f42`: 53 tests passed, 0 failed.
- Palette files: the tests of this area at commit `a8364d9`: 34 passed, 0 failed.
- An independent program drew the layers of an exported OpenRaster file. The largest difference
  to the expected picture was 0.0025 on a scale from 0 to 1.
- Python `zipfile` and `xml.etree`, `xmllint` and `identify` read the exported OpenRaster file.

- All tests of this area in the merged program of 23:19 UTC, before commit `c662990`: 86 passed,
  0 failed, 1 ignored. They include the readers for ASL, CSH, ACV, ALV, AHU, CHA, ICO, CUR, ICNS,
  PCX, DDS, WBMP, XBM, XPM, XCF and KRA files.

These tests did not run yet: `a_failed_command_changes_nothing`, and the new PGM check in the test
`documents_save_in_all_formats` of the deep area.

The tests make their files in memory. No file from GIMP, Krita, Photoshop or another program was
read, and no independent program read the preset, web and picture files yet.

Python copies of the functions gave these results: the exported gradient stops of the test have an
error of 0.0019 or less, all built-in patterns pass the seam test, and the BC7 part tables agree
with the anchor tables.

## Performance

Not measured.

## Limits

- The curve of the Photoshop option "smoothness" and the Photoshop generator for noise gradients
  are not public. Colors change in a straight line on each side of the midpoint. Noise gradients
  keep their settings but look different.
- The GRD version 3 layout is not public. The reader was tested only with a file made by hand.
- Gray colors in ACO files are written as RGB, because programs do not agree about the direction
  of the gray scale.
- The JPEG encoder writes only baseline files and has no option for the chroma resolution. The
  WebP encoder is lossless.
- An XMP or EXIF block that is larger than 65,533 bytes cannot go into a JPEG file. The save
  command gives an error.
- The reader removes the preview picture and the private notes of the camera maker.
- `mergedimage.png` in an OpenRaster file shows groups and clipping only if the compositor of the
  program does.
- The XCF reader skips paths, extra channels, text data, the effects of GIMP 3 and a floating
  selection. The KRA reader does not read layers.
- These parts of the plan do not exist: SHC files, CUBE and 3DL export, a reader for the layers of
  KRA files, image maps, and CSS export of layer styles.
- Asset export does not accept groups. A layer name can give a size in percent or pixels, not in
  inches or centimeters.
