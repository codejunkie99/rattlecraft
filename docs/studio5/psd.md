# PSD and PSB files

## Purpose

This area opens and saves Adobe Photoshop files (PSD and PSB). The writer keeps the bytes of each part that the user did not change.

**Status:** The file model and the conversions of colors, paths, gradients, patterns and effects are compiled and tested. The adjustments, the import, the export and the commands are not compiled and not tested. The builds were stopped before their first compile.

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

The project file has the original file in the chunk `source.psd`.

## File formats

The model reads and writes PSD (version 1) and PSB (version 2), with 1, 8, 16 and 32 bits, and with raw, RLE, ZIP and ZIP prediction data. Each unknown block and resource keeps its bytes.

Decisions:

- A layer group is above its layers in the list. The layers have the group id in `parent_id`.
- If the document did not change, the writer gives the original bytes. Then the options have no effect.
- If the user paints on a type layer, a smart object or a shape, the file has a pixel layer.
- A new type layer, shape or smart object goes into the file as a pixel layer.
- `auto` selects PSB if a side is larger than 30,000 pixels or if the file is larger than 2 GB.

## Checks

These checks ran on the code of the first two commits:

- Model: 24 files gave the same bytes after a read and a write. This includes all truncations of small files, 400 damaged variants of each file, and the change from PSD to PSB and back.
- Last test run of the area: 33 tests passed and 1 failed. The failed test was the round trip of 8-bit Lab colors (error 10, limit 9). The encoder has a correction, and the limit is the same. The test did not run again.
- ImageMagick read the 15 generated test files with the correct size, depth and color space. For one PSB file it read only the merged image. Pillow read all PSD files with 1 and 8 bits. It does not support the other files.

These checks did not run: all tests in `adjust.rs` and `document_tests.rs`, the check of exported files with other programs, and the performance measurement.

No file from Adobe Photoshop was available. The test files come from a separate generator and from ImageMagick.

## Performance

Not measured.

## Limits

- Font, size, color and paragraphs of type layers are not read. The file keeps them.
- Smart objects show their stored pixels. The embedded files, filters and transforms are only kept.
- Artboards, layer comps, slices, the grid, print data, XMP and EXIF are only kept.
- Vector masks become pixel masks in the document. If the user changes such a mask, the path is lost.
- The feather of a mask is kept in the file, but the document does not show it.
- The merged image has a precision of 8 bits, except for files without layers.
- The document can have up to 16,384 pixels on a side. The decoded layers can use up to 4 GB.
- The first item of a list with more than one effect is the top effect. This is an assumption.
