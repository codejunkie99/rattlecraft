# Print

## Purpose

The print area makes pages from a document. It writes PDF files, draws a print preview, makes one plate for each ink, keeps a print queue, and sends jobs to a printer. The code is in `rust-engine/src/studio5/print/`.

## Commands

All lengths use the unit in the parameter `units`. The default unit is the inch. A parameter with a wrong type or a value out of range gives an error that names the parameter. An unknown parameter gives a warning in the result.

| Id | Parameters | Result |
|---|---|---|
| `file.print` | `destination` (`pdf`, `printer`; default `pdf`), `path`, `printer`, `copies` 1–999 (1), `sides`, `colorMode`, `hold` (false), page setup, output | The facts of the layout. For a file: `path`, `bytes`. For a printer: the job |
| `file.pageSetup` | Page setup, `useForNewDocuments` (false), `reset` (false) | The layout and `setup`. The project keeps the setup |
| `file.printOneCopy` | `printer` | The job. The command uses the saved setup |
| `file.printTiles` | The target of `file.print`, tile parameters, output | One PDF page for each tile |
| `file.print.picturePackage` | The target of `file.print`, package parameters, output | Copies of the image on the pages |
| `file.export.exportPdf` | `path`, page setup, output, `areas` | A PDF file. The page has the size of the image |
| `file.print.preview` | `command`, `page` 1–2000 (1), `maxWidth` and `maxHeight` 16–8192 (800), `paperColor`, `showMargins` (true), `showBoxes` (false), `path`, and all parameters of `command` | A PNG file with one page |
| `file.export.separations` | Separation parameters, page setup, `spotChannels` | One plate for each ink |
| `file.print.inkCoverage` | `limit` 1–3100 (300), `path`, `area`, `spotChannels` | `max`, `average`, `maxAt`, `overPercent`, `inks`. With `path`: a PNG map |
| `file.print.printers` | `printer` | The list of printers. With `printer`: the command keeps this choice |
| `file.submitPrintJob` | The parameters of `file.print` without `destination` and `path` | The job. Without a printer, the job waits in the queue |
| `file.printQueue` | `action`, `id`, `place` 1–5000 (1), `printer` | `jobs`, `paused`, `folder`, and `ui_action` with the value `printQueue` |

`file.print`, `file.printQueue` and `file.submitPrintJob` replace the commands of the base session.

### Page setup

| Parameter | Values | Default |
|---|---|---|
| `units` | `in`, `mm`, `cm`, `pt`, `pica` | `in` |
| `paper` | A name in `paper::PAPERS`, `custom`, `image` | `Letter` |
| `paperWidth`, `paperHeight` | Size for `custom` | 8.5, 11 |
| `orientation` | `portrait`, `landscape`, `auto` | `portrait` |
| `pageBox` | `sheet`: the paper is the sheet. `trim`: the paper is the cut size, and the sheet grows for the marks | `sheet` |
| `marginTop`, `marginRight`, `marginBottom`, `marginLeft` | 0 or more | 0.5 inch |
| `area` | `document`, `selection` | `document` |
| `position` | `center`, `custom` (`x`, `y` from the top left corner of the page) | `center` |
| `scaleMode` | `shrinkToFit`, `printSize`, `percent`, `fit`, `fill`, `size` | `shrinkToFit` |
| `scale` | 0.1–100000 percent, for `percent` | 100 |
| `printWidth`, `printHeight` | Size for `size`. Zero means: use the side ratio | 0 |
| `bleed` | The part of the image outside the cut line | 0 |
| `cornerCropMarks`, `centerCropMarks`, `registrationMarks`, `colorBars`, `labels`, `description` | true, false | false |
| `descriptionText` | Text. An empty text gives the title, the size and the resolution | empty |
| `markOffset` | Distance between the bleed and the marks | 0.1 inch |
| `background`, `borderColor` | Color | white, black |
| `borderWidth` | The border is inside the edge of the image | 0 |
| `emulsionDown`, `negative` | Mirror or invert the complete page | false |

The print size of an image is its pixel size divided by the resolution of the document. A document with the resolution 0 uses 72 pixels for each inch.

### Output

| Parameter | Values | Default |
|---|---|---|
| `colorSpace` | `auto`, `profile` (ICCBased), `rgb`, `cmyk`, `gray` | `auto` |
| `bitDepth` | `auto`, `8`, `16` | `auto` |
| `transparency` | `flatten` on the background color, `softMask` | `flatten` |
| `compression` | `flate`, `jpeg` | `flate` |
| `quality` | 1–100, for `jpeg` | 90 |
| `maxPpi` | 0–10000. Zero keeps all pixels | 0 |
| `outputIntent` | true, false | true |
| `spotChannels` | Names of saved channels, as a list or a text with commas | empty |
| `title`, `author`, `subject`, `keywords` | Text | The title of the document |

### Other parameters

- Tiles: `scaleMode` (`printSize`, `percent`, `size`, `pagesWide`), `scale`, `printWidth`, `printHeight`, `pagesWide` 1–100 (2), `overlap` (0.5 inch), and the marks.
- Package: `package` (a name in `layout::PACKAGES`, `grid`, `custom`), `rows` and `columns` 1–50 (2), `gap` (0), `fill` (true), `rotate` (true).
- Separations: `path`, `format` (`pdf`, `png`, `tiff`), `inks`, `screen` (`continuous`, `halftone`), `deviceResolution` 72–10000 (2400), `frequency` 1–1000 (133), `dotShape` (`round`, `ellipse`, `line`, `square`, `diamond`, `cross`), `angleCyan` (15), `angleMagenta` (75), `angleYellow` (0), `angleBlack` (45), `angleSpot` (45), `inkLimit` 1–3100 (300).
- Queue actions: `show`, `refresh`, `pause`, `resume`, `hold`, `release`, `cancel`, `retry`, `moveUp`, `moveDown`, `moveTo`, `setPrinter`, `clearHistory`.

### Parameters that `ParamSpec` cannot describe

| Command | Parameter | Form |
|---|---|---|
| `file.export.exportPdf` | `areas` | `[{"name": text, "x": n, "y": n, "w": n, "h": n}]` in pixels. Each area is one page. `name` becomes the page label |
| `file.print.picturePackage` | `sizes` | `[{"count": n, "w": length, "h": length}]` |
| `file.export.separations` | `screens` | `[{"ink": name, "frequency": n, "angle": n, "shape": name}]` |

## Session state

`session.v5.print` has these public fields:

- `setup`: the page setup of the document. The project file contains it. It is not a step in the undo history.
- `default_setup`: the page setup for new documents. It stays in memory only.
- `output`: the output options.
- `printer`: the name of the chosen printer.
- `queue`: the jobs, the pause state, the folder and the print server.

The UI can use these functions:

- `commands::current_setup(&session)` gives the page setup. A dialog must start from `current_setup(&session).to_json()`, because `Area::params` gives only the default values.
- `commands::request(&session, id, &params)` makes a `Request` from the parameters of a command.
- `output::layout(&session, &request)` gives the pages without the pixels.
- `output::preview_images(&session, &request)` gives the images for the preview.
- `preview::draw(&page, &images, &PreviewOptions)` draws a page into a `Surface`. A dialog can keep the images and call `layout` and `draw` for each change.
- `output::ink_image`, `separations::coverage` and `separations::ink_view` give the inks and the ink map.
- `commands::queue(&mut session)` reads the queue from the disk and returns it.
- `commands::is_length(&spec)` tells if a parameter is a length in the unit of the setup.

### Contact sheets for other areas

`output::contact_sheet(&setup, &images, &ContactOptions, &OutputOptions, created)` makes a PDF file from a list of names and surfaces. The colors must be sRGB. The function reduces each image to 300 pixels for each inch, or to `max_ppi`.

### Hook for vector text and shapes

The PDF file contains the document as an image. A later step can add vector objects:

1. Convert each object to a `shape::Shape` with an `Outline`.
2. Use `Placed::map` to change document pixels to points on the page.
3. Add the shapes to `Page::shapes` before the call of `pdf::write`.

The PDF writer and the preview draw these shapes above the image. The marks use the same method.

## File formats

- PDF 1.7 with a cross-reference table, `MediaBox`, `BleedBox`, `TrimBox`, page labels, document information and XMP metadata.
- Images use Flate or baseline JPEG. Color spaces are DeviceGray, DeviceRGB, ICCBased and DeviceCMYK. Spot inks use DeviceN.
- A CMYK file has an output intent when `session.v5.color.press_profile` is a CMYK printer profile. The file is a "PDF with output intent". The program does not claim conformity with PDF/X, because it does not check all rules of that standard.
- Plates are PDF pages, gray PNG files or gray TIFF files with PackBits. A halftone plate has 1 bit for each device pixel.
- The queue is a folder with `queue.json` and one PDF file for each job that is not finished. The folder is `rattlecraft/print` in the state directory of the user (`XDG_STATE_HOME` or `~/.local/state` on Linux). A confined session uses `spool` in its write folder. Job numbers count up and do not depend on the time.

### Printers

The program looks for a print server in this order: `CUPS_SERVER`, the CUPS sockets, `localhost:631`, and then the programs `lp`, `lpstat` and `cancel`. It speaks IPP over HTTP/1.1. The time limit is 0.5 seconds for a connection and 5 seconds for a reply. A confined session opens no connection and starts no program.

## Decisions

- Print without parameters writes a PDF file, as in the base session.
- The bleed is a part of the image. The cut line is inside the image by this distance.
- A job that fails keeps its file, so the user can start it again. A printed or cancelled job loses its file.
- The queue keeps 200 finished jobs as history.

## Checks

These checks ran on 21 December 2026:

- The complete test run of the merged engine includes all tests of this area. The result is in the [test report](../TEST_REPORT.md). These tests cover the layout, the marks, the PDF writer, the JPEG encoder, the color profile, the IPP messages, the printer connection and the queue. The connection tests use a small IPP server in the test module, on a TCP port and on a Unix socket.

- `pdfinfo` and `pdftoppm` read the 27 correct sample files without a message. `pdfimages` read the pictures in them. The difference to the source is 0 for RGB pictures and for pictures with an ICC profile, at most 1 level for 16-bit pictures, and at most 2 levels for JPEG pictures.

These checks did not run:

- A separate reader for the cross-reference table, LittleCMS, and the frequency analysis of the halftone screens.

To make the sample files for these checks, set `PRINT_SAMPLES` to an empty folder and run the ignored test `write_sample_files`. This test checks nothing itself.

No real printer was tested. The computer for the tests has no CUPS and no program `lp`.

## Performance

No time was measured. The test `write_sample_files` writes the times for an image of 1920 x 1080 pixels into `facts.json`.

## Limits

- CMYK colors and JPEG images have 8 bits for each channel.
- The program loses the setup for new documents when it stops.
- The smallest page is 3 x 3 points. A smaller image keeps its size on this page.
- The text and the shapes of the document are pixels in the PDF file.
- A PDF file from Save As has the print options `flatten` and `flate`, if the parameters do not change them.
- A saved channel has no flag for a spot ink. The user gives its name in `spotChannels`.
- Two programs that change the queue at the same moment can lose a change. There is no file lock.
- The program does not support a print server with a password.
- `lpstat` does not tell if a finished job was printed or cancelled.
- Direct printing does not work on Windows. The program tells the user to print the PDF file.
