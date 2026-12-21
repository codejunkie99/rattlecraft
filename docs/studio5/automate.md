# Automate: actions, batch, layer comps, data sets and scripts

Code: `rust-engine/src/studio5/automate/`. State: `session.v5.automate`.

## Purpose

This area repeats work. It records and plays actions. It runs an action on many files. It stores
layer comps. It fills a template from a table. It has scripts for layers and files, and a small
expression language for conditions, numbers and names.

## Status

- Commit `cb41cee` has the action sets, the recorder, the player and the expression language.
  It compiled. Its 32 unit tests passed.
- All other parts came after that commit. Their tests did not run.
  These parts are: batch, Image Processor, droplet, layer comps, variables and data sets, scripts,
  watermark, sheets, metadata copy and `.atn` files.

## Commands

Each command has a `ParamSpec` list. A command without parameters uses the defaults or gives an
error with the name of the missing parameter. More keys that are not in a dialog are below the
table.

| Id | Parameters: range or choices (default) | Result |
| --- | --- | --- |
| `actions.addStep` | `command` text (image.autoTone); `at` text (blank); `dialog` true or false (false); `enabled` true or false (true) | Replaces the command of the base |
| `actions.delete` | `action` text (blank); `set` text (blank) | Replaces the command of the base |
| `actions.deleteSet` | `set` text (blank) | Delete a set and all its actions |
| `actions.deleteStep` | `step` text (0) | Remove a step from an action |
| `actions.duplicate` | `action` text (blank); `set` text (blank) | Replaces the command of the base |
| `actions.duplicateStep` | `step` text (0) | Copy a step below itself |
| `actions.editStep` | `step` text (0); `command` text (blank); `enabled` true or false (true); `dialog` true or false (false) | Change the command or the parameters of a step |
| `actions.evaluate` | `expression` text (blank) | Return the value of an expression for the current document |
| `actions.exportJson` | `path` file json | Replaces the command of the base |
| `actions.importJson` | `path` file json, atn | Replaces the command of the base |
| `actions.insertCondition` | `test` one of landscape, portrait, square, widthMoreThan, widthLessThan, heightMoreThan, heightLessThan, mode, depth, hasSelection, hasAlpha, unsaved, moreThanOneLayer, layerKind, layerMask, vectorMask, layerEffects, background, layerVisible, layerLocked, hasCommand, custom (landscape); `value` text (blank); `condition` text (blank); `thenAction` text (blank); `elseAction` text (blank); `wrap` 0 to 1000 (0); `at` text (blank) | Add a step that runs one of two lists or actions |
| `actions.insertLoop` | `count` text (2); `while` text (blank); `max` 1 to 1000000 (1000); `loopAction` text (blank); `wrap` 0 to 1000 (0); `at` text (blank) | Add a step that repeats a list or an action |
| `actions.insertMenuItem` | `command` text (blank); `at` text (blank) | Add a menu command that opens its dialog when the action runs |
| `actions.insertPath` | `at` text (blank) | Add the active path to the action |
| `actions.insertStop` | `message` text (Continue when you are ready.); `allowContinue` true or false (true); `at` text (blank) | Add a message. The action waits until the user continues |
| `actions.list` | `steps` true or false (false); `builtIn` true or false (true) | Return all sets, actions and steps, with colors and function keys for the button mode |
| `actions.load` | `path` file json, atn; `replace` true or false (false) | Add actions from a JSON file or a Photoshop ATN file |
| `actions.loadBuiltIn` | `set` one of all, Web and Social Media, Black and White, Photo Effects, Retouching, Frames and Marks, Production (all) | Add the built-in sets to the action list |
| `actions.move` | `action` text (blank); `set` text (blank); `toSet` text (blank); `position` 0 to 9999 (0) | Change the position of an action or move it to another set |
| `actions.moveStep` | `step` text (0); `to` text (blank); `up` true or false (true) | Change the position of a step, also into a condition or a loop |
| `actions.new` | `name` text (blank); `set` text (blank); `functionKey` text (blank); `color` one of none, red, orange, yellow, green, blue, violet, gray (none) | Replaces the command of the base |
| `actions.newSet` | `name` text (blank) | Make an empty set for actions |
| `actions.play` | `action` text (blank); `set` text (blank); `from` text (0); `onError` one of undo, stop, continue (undo); `undoSteps` one of one, each (one); `stops` one of pause, skip (pause); `speed` one of accelerated, stepByStep, pause (accelerated); `pauseSeconds` 0.1 to 60.0 (1.0); `maxSteps` 1 to 1000000 (10000); `maxDepth` 1 to 64 (16) | Replaces the command of the base |
| `actions.record` | `name` text (blank); `set` text (blank); `at` text (blank) | Add each command to the active action or to a new action |
| `actions.rename` | `name` text (blank); `action` text (blank); `set` text (blank) | Change the name of an action |
| `actions.renameSet` | `name` text (blank); `set` text (blank) | Change the name of a set |
| `actions.resume` | `skip` true or false (false) | Continue an action that waits at a message, a dialog or a step |
| `actions.save` | `path` file json, atn; `format` one of json, atn (json); `set` text (blank) | Write actions to a JSON file or a set to a Photoshop ATN file |
| `actions.select` | `action` text (blank); `set` text (blank); `step` text (0) | Make an action and a step active |
| `actions.setColors` | `foreground` color ([0, 0, 0]); `background` color ([255, 255, 255]) | Set the two colors. An action can record this step |
| `actions.setOptions` | `name` text (blank); `functionKey` text (blank); `color` one of none, red, orange, yellow, green, blue, violet, gray (none); `action` text (blank); `set` text (blank) | Set the name, the function key and the button color of an action |
| `actions.setPlayback` | `speed` one of accelerated, stepByStep, pause (accelerated); `pauseSeconds` 0.1 to 60.0 (1.0) | Set the speed: accelerated, step by step, or with a pause after each step |
| `actions.stepForward` | `action` text (blank); `set` text (blank) | Run one step of the active action |
| `actions.stopPlayback` | None | End an action that waits. The document keeps the result of the steps that ran |
| `actions.stopRecording` | None | End the recording |
| `actions.toggleDialog` | `step` text (0) | Let the user change the parameters when the step runs |
| `actions.toggleStep` | `step` text (0) | Include a step in the playback or skip it |
| `actions.undoEdit` | None | Return to the action list before the last change |
| `file.automate.batch` | `input` folder; `subfolders` true or false (false); `keepFolders` true or false (false); `include` text (blank); `action` text (blank); `set` text (blank); `output` folder; `pattern` text ({name}); `start` 0 to 1000000 (1); `date` text (blank); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (jpg); `quality` 1 to 100 (90); `width` 0 to 16384 (0); `height` 0 to 16384 (0); `mode` one of fit, fill, stretch (fit); `enlarge` true or false (false); `matte` color ([255, 255, 255]); `conflict` one of rename, overwrite, skip (rename); `onError` one of continue, stop (continue); `log` file txt, log; `keepMetadata` true or false (true); `parallel` 0 to 64 (0); `memoryMb` 64 to 1048576 (2048); `overwriteSources` true or false (false); `dryRun` true or false (false) | Run an action on many files and write the results |
| `file.automate.createDroplet` | `path` file json; `action` text (blank); `set` text (blank); `output` folder; `pattern` text ({name}); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (jpg); `quality` 1 to 100 (90); `width` 0 to 16384 (0); `height` 0 to 16384 (0); `conflict` one of rename, overwrite, skip (rename) | Store an action and the batch settings in one file for the command line |
| `file.automate.exportCopy` | `dir` folder; `pattern` text ({doc.name}); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (jpg); `quality` 1 to 100 (90); `width` 0 to 16384 (0); `height` 0 to 16384 (0); `mode` one of fit, fill, stretch (fit); `enlarge` true or false (false); `matte` color ([255, 255, 255]); `date` text (blank); `conflict` one of rename, overwrite, skip (rename) | Write a copy with a size, a format and a name pattern. The document does not change |
| `file.automate.imageProcessor` | `input` folder; `subfolders` true or false (false); `output` folder; `pattern` text ({name}); `jpeg` true or false (true); `quality` 1 to 100 (90); `jpegWidth` 0 to 16384 (0); `jpegHeight` 0 to 16384 (0); `psd` true or false (false); `psdWidth` 0 to 16384 (0); `psdHeight` 0 to 16384 (0); `tiff` true or false (false); `tiffWidth` 0 to 16384 (0); `tiffHeight` 0 to 16384 (0); `png` true or false (false); `pngWidth` 0 to 16384 (0); `pngHeight` 0 to 16384 (0); `action` text (blank); `set` text (blank); `conflict` one of rename, overwrite, skip (rename); `keepMetadata` true or false (true); `parallel` 0 to 64 (0); `memoryMb` 64 to 1048576 (2048); `dryRun` true or false (false) | Write JPEG, PSD, TIFF and PNG files with different sizes from many files |
| `file.automate.runDroplet` | `path` file json; `input` folder; `output` folder | Run a droplet file on many files |
| `file.automate.watermark` | `text` text (© {doc.name}); `image` file png, jpg, webp, psd; `position` one of topLeft, top, topRight, left, center, right, bottomLeft, bottom, bottomRight (bottomRight); `size` 0.1 to 100.0 (4.0); `opacity` 1.0 to 100.0 (60.0); `color` color ([255, 255, 255]); `font` one of regular, medium, semibold, mono (semibold); `angle` -360.0 to 360.0 (0.0); `margin` -50.0 to 50.0 (2.0); `shadow` true or false (true); `tile` true or false (false); `spacing` 0.0 to 1000.0 (60.0) | Add a layer with a text or a picture, one time or as a pattern |
| `file.scripts.conditionalModeChange` | `from` text (blank); `to` one of RGB, Gray, CMYK, Lab, Indexed, Bitmap (RGB); `depth` 0 to 32 (0); `flatten` true or false (false) | Change the color mode and the bit depth when the document has another one |
| `file.scripts.contactSheet` | `input` folder; `subfolders` true or false (false); `paper` one of A4, A3, A5, Letter, Legal, Tabloid, 8 x 10 in, 10 x 15 cm, custom (A4); `landscape` true or false (false); `ppi` 10 to 1200 (150); `columns` 1 to 100 (4); `rows` 1 to 100 (5); `across` true or false (true); `rotate` true or false (false); `margin` 0.0 to 200.0 (10.0); `gap` 0.0 to 100.0 (4.0); `captions` true or false (true); `showExtension` true or false (false); `fontSize` 2.0 to 72.0 (8.0); `background` color ([255, 255, 255]); `textColor` color ([40, 40, 40]); `page` 1 to 100000 (1); `outputDir` folder; `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (jpg) | Put many images with their names on pages |
| `file.scripts.deleteAllEmptyLayers` | `groups` true or false (true) | Replaces the command of the base |
| `file.scripts.exportLayers` | `dir` folder; `pattern` text ({prefix}{index:04}_{name}); `prefix` text (blank); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (png); `quality` 1 to 100 (90); `scope` one of all, visible, selected, active (all); `groups` one of separate, merged (separate); `trim` true or false (false); `width` 0 to 16384 (0); `height` 0 to 16384 (0); `matte` color ([255, 255, 255]); `conflict` one of rename, overwrite, skip (rename) | Write each layer to its own file |
| `file.scripts.fitImage` | `width` 0 to 16384 (1920); `height` 0 to 16384 (1920); `mode` one of fit, fill, stretch (fit); `enlarge` true or false (false) | Change the size so that the image fits into a box or fills it |
| `file.scripts.flattenAllLayerEffects` | `rasterize` true or false (true) | Draw the effects of each layer into its pixels |
| `file.scripts.flattenAllMasks` | None | Replaces the command of the base |
| `file.scripts.loadFilesIntoStack` | `input` folder; `subfolders` true or false (false); `align` true or false (false); `smartObject` true or false (false) | Open many files as the layers of one document |
| `file.scripts.picturePackage` | `layout` one of 1 of 8 x 10, 2 of 5 x 7, 4 of 4 x 5, 8 of 2.5 x 3.5, 1 of 5 x 7 and 4 of 2.5 x 3.5, 2 of 4 x 5 and 4 of 2.5 x 3.5 (2 of 5 x 7); `ppi` 36 to 1200 (300); `mode` one of fill, fit (fill); `label` text (blank); `path` file jpg, png, tiff, psd; `background` color ([255, 255, 255]) | Put one image several times on a page of 8 x 10 inches |
| `file.scripts.renameLayers` | `pattern` text ({name}); `scope` one of all, visible, selected, active (all); `start` -1000000 to 1000000 (1); `step` -1000 to 1000 (1); `order` one of bottom, top (bottom); `find` text (blank); `replace` text (blank) | Give many layers names from a pattern with numbers |
| `file.scripts.selectLayers` | `name` text (blank); `kind` one of any, pixel, group, adjustment, fill, type, shape, smartObject (any); `blend` text (blank); `color` one of any, none, red, orange, yellow, green, blue, violet, gray (any); `effects` one of any, yes, no (any); `mask` one of any, yes, no (any); `locked` one of any, yes, no (any); `visible` one of any, yes, no (any); `clipped` one of any, yes, no (any); `condition` text (blank); `action` one of replace, add, subtract, intersect (replace) | Select layers by name, kind, blend mode, color, effects, mask or lock |
| `file.scripts.splitTiles` | `dir` folder; `columns` 1 to 1000 (2); `rows` 1 to 1000 (2); `tileWidth` 0 to 16384 (0); `tileHeight` 0 to 16384 (0); `overlap` 0 to 4096 (0); `pattern` text ({doc.name}_r{row:02}_c{column:02}); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (png); `quality` 1 to 100 (90); `matte` color ([255, 255, 255]); `conflict` one of rename, overwrite, skip (rename) | Write the image as a grid of files |
| `file.scripts.statistics` | `statistic` one of mean, median, maximum, minimum, range, sum, variance, standardDeviation, skewness, kurtosis, entropy (median); `input` folder; `subfolders` true or false (false) | Combine images or layers: median, mean, maximum and other values |
| `image.variables.addDataSet` | `name` text (blank) | Replaces the command of the base |
| `image.variables.applyDataSet` | `index` 0 to 99999 (0); `name` text (blank) | Replaces the command of the base |
| `image.variables.check` | None | Find missing values, files and layers, with the row and the column |
| `image.variables.define` | `name` text (var1); `kind` one of auto, text, visibility, pixels (auto); `layer` text (blank); `method` one of fit, fill, asIs, conform (fit); `align` one of topLeft, top, topRight, left, center, right, bottomLeft, bottom, bottomRight (center); `clip` true or false (false) | Replaces the command of the base |
| `image.variables.deleteDataSet` | `index` 0 to 99999 (0); `name` text (blank); `all` true or false (false) | Delete one data set or all of them |
| `image.variables.endPreview` | None | Return to the document before the preview |
| `image.variables.exportAll` | `dir` folder; `pattern` text ({set}); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (png); `quality` 1 to 100 (90); `width` 0 to 16384 (0); `height` 0 to 16384 (0); `matte` color ([255, 255, 255]); `conflict` one of rename, overwrite, skip (overwrite); `continueOnError` true or false (false) | Replaces the command of the base |
| `image.variables.exportDataSets` | `path` file csv, tsv, json | Write the data sets to a CSV, TSV or JSON file |
| `image.variables.importDataSets` | `path` file csv, tsv, txt, json; `encoding` one of auto, utf-8, utf-16le, utf-16be, windows-1252 (auto); `separator` one of auto, comma, semicolon, tab, bar (auto); `nameColumn` text (blank); `replace` true or false (true) | Read data sets from a CSV, TSV or JSON file |
| `image.variables.list` | None | Return the variables and the data sets |
| `image.variables.nextDataSet` | None | Apply the data set after the active one |
| `image.variables.preview` | `index` 0 to 99999 (0); `name` text (blank); `path` file png, jpg | Show a data set as one undo step until the preview ends, or write it to a file |
| `image.variables.previousDataSet` | None | Apply the data set before the active one |
| `image.variables.remove` | `name` text (blank); `layer` text (blank); `all` true or false (false) | Remove a variable from its layers |
| `image.variables.renameDataSet` | `newName` text (blank); `index` 0 to 99999 (0); `name` text (blank) | Change the name of a data set |
| `image.variables.setValue` | `variable` text (blank); `value` text (blank); `index` 0 to 99999 (0); `set` text (blank) | Change one value of a data set |
| `layer.comps.apply` | `comp` text (blank); `index` 0 to 999 (0) | Give the layers the state of a comp |
| `layer.comps.delete` | `comp` text (blank); `index` 0 to 999 (0) | Delete a comp. The layers do not change |
| `layer.comps.duplicate` | `comp` text (blank); `index` 0 to 999 (0) | Copy a comp |
| `layer.comps.export` | `dir` folder; `pattern` text ({doc.name}_{index:04}_{name}); `format` one of jpg, png, webp, tiff, psd, bmp, tga, qoi, ppm, rcraft, ora (png); `quality` 1 to 100 (90); `comp` text (blank); `width` 0 to 16384 (0); `height` 0 to 16384 (0); `matte` color ([255, 255, 255]); `conflict` one of rename, overwrite, skip (rename) | Write one file for each comp |
| `layer.comps.list` | None | Return all comps and their missing layers |
| `layer.comps.move` | `to` 0 to 999 (0); `comp` text (blank); `index` 0 to 999 (0) | Change the position of a comp in the list |
| `layer.comps.new` | `name` text (blank); `comment` text (blank); `visibility` true or false (true); `position` true or false (true); `appearance` true or false (true); `smartObjects` true or false (false) | Store the visibility, the position and the appearance of all layers |
| `layer.comps.next` | None | Apply the comp after the applied one |
| `layer.comps.previous` | None | Apply the comp before the applied one |
| `layer.comps.restoreLast` | None | Return to the state before the first comp |
| `layer.comps.setOptions` | `comp` text (blank); `index` 0 to 999 (0); `name` text (blank); `comment` text (blank); `visibility` true or false (true); `position` true or false (true); `appearance` true or false (true); `smartObjects` true or false (false) | Change the name, the comment and the stored parts of a comp |
| `layer.comps.setSmartObjectComp` | `smartComp` 0 to 2147483647 (0); `comp` text (blank); `index` 0 to 999 (0) | Store the number of a comp inside the active smart object |
| `layer.comps.update` | `comp` text (blank); `index` 0 to 999 (0) | Store the current state of the layers in a comp |

Keys without a `ParamSpec`:

- `files`: a list of paths. `file.automate.batch`, `imageProcessor`, `runDroplet` and the scripts
  for many images accept it in place of `input`.
- `steps`: a list of steps. `actions.new`, `file.automate.batch` and `createDroplet` accept it.
- `values`: an object with one text for each variable, for `image.variables.addDataSet`.
- `outputDir`: a folder for all pages of `file.scripts.contactSheet`. Without it, the command opens
  one page as a document.
- Contact Sheet, Picture Package, Load Files into Stack and Statistics make a new document as one
  undo step. The new document has no file, so a save does not write over the old file. After an
  undo, the old document comes back, but its title and its file name do not.

### Actions

- A step has a command id, parameters, an on/off flag and a dialog flag. Other steps are: message
  (stop), path, condition, loop, and an event of an `.atn` file that has no equal command.
- The player skips a command that does not exist, and reports it in `skipped`.
- `onError`: `undo` returns to the document before the action. `stop` keeps the steps that ran.
  `continue` goes on. The error has the number of the step.
- `undoSteps`: `one` makes one undo step for the action. `each` makes one for each command.
  With `each`, an action keeps at most 50 steps and 512 MB for them. The first commands of a
  longer action are one step.
- An action stops with an error at the step limit (default 10,000, largest 1,000,000) or at the depth
  limit (default 16, largest 64). An action that plays itself stops at the depth limit.
- A message or a dialog pauses the action. The result has `paused`. `actions.resume` continues.
- The built-in library has 6 sets with 52 actions.

### Expressions and name patterns

- Operators: `+ - * / %`, comparisons, `and`, `or`, `not`. Limits: 4096 characters, 512 nodes,
  depth 32, 8192 characters of text. There is no way to run code or to read a file.
- Names start with `doc.`, `layer.` and similar groups. `actions.evaluate` shows a value.
- A pattern has parts in braces: `{name}`, `{index:03}`, `{width}`, `{upper(layer.name)}`.
- A name for a file never has a path separator from data. The limit is 180 characters.
- `{date}` is the parameter `date`. The engine does not read the clock.

### Batch

- Each file has its own session. The names come in the order of the input, so the number of workers
  has no effect on the names. `parallel` 0 uses the processor cores, 8 at most.
- `memoryMb` holds back a file until the files before it are done.
- An output never replaces an input file, unless `overwriteSources` is true.
- `dryRun` reads and runs all steps and writes nothing.
- `keepMetadata` copies EXIF, XMP and IPTC data for JPEG and PNG outputs, with the new size.
- A droplet is a JSON file with the action, the action library and the settings. The result of
  `createDroplet` has the command line in `cli`.

### Layer comps

- A comp stores visibility, position and appearance by layer id. The order of the layers has no
  effect. A deleted layer gives a warning.
- The number of a comp inside a smart object is only stored. The smart object does not change.
- A mask does not move with the position of a comp.

### Variables and data sets

- A variable belongs to a layer id. The kinds are text, visibility and pixels.
- Tables: CSV and TSV with UTF-8, UTF-16 and Windows-1252. Limits: 64 MB, 100,000 rows, 1000 columns,
  2,000,000 cells. Messages have the row and the column.

## Session state

Application state (stays on a new document): `library`, `active`, `cursor`, `speed`, `paused`,
`progress`. Document state: `variables`, `data_sets`, `active_data_set`, `comps`, `origin`, `preview`,
`selected_layers`.

| Function | Use |
| --- | --- |
| `State::save_application()`, `load_application(&Value)` | The settings file of the application |
| `automate::record(session, id, params, result)` | The hook after each command of the user |
| `actions::action_to_play(session, params)` | Finds an action |
| `player::Playback::{new, start_at, next_path, answer_dialog, skip_dialog}` | A playback with pauses |
| `player::execute(session, playback)` | Runs until the end or a pause |
| `model::rows(steps)` | The visible lines of the actions panel |
| `builtin::library()` | The built-in actions |
| `batch::{plan, plan_processor}`, `batch::run(job, progress)` | A batch on a thread of the UI |
| `batch::Progress::{counts, cancel, is_cancelled, reset}` | Done, failed and total; cancel |
| `batch::{count_inputs, folder_exists, format_extension}` | Checks for the batch dialog |
| `variables::leave_preview(session)` | Ends the preview of a data set and takes its undo step back |
| `comps::{to_json, from_json, psd_resource, read_psd_resource, psd_layer_data}` | Files |
| `sheets::{PAPERS, PACKAGE_NAMES, STATISTICS, default_folder}` | Lists for the dialogs |

## File formats

- Actions: JSON. The reader also accepts the old list with `name`, `set` and `steps`.
- `.atn`: version 16. The reader converts the events that have an equal command. It keeps the other
  events and reports them.
- Data sets: CSV, TSV and JSON.
- Droplet: JSON with `"type": "rattlecraft-droplet"` and `"version": 1`.
- Project chunks: `variables` and `comps`, as JSON.
- PSD: a neutral structure for resource 1065 and for the layer data `cmls`.

## Checks

| Check | Result |
| --- | --- |
| Unit tests at `cb41cee` (`--lib studio5::automate`) | 32 passed, 0 failed |
| Unit tests of the later parts | Not run |
| Complete engine test suite | Not run |
| Comparison with other programs (Pillow, ImageMagick) | Not run |

## Performance

Not measured.

## Limits

- The layout of `.atn` files, the event conversion, resource 1065 and `cmls` come from memory. No file
  of Photoshop was available for a test.
- A smart object of a stack holds the flat image of the stack.
- `align` in "Load Files into Stack" needs a command of another area. Without it, the result has a
  warning.
- "Flatten All Layer Effects" can differ a little for effects with a Screen mode.
- The size of the image of a layered output comes from `image.imageSize`, which makes each pixel layer
  as large as the document.
- A step that saves a flat copy of a document with layers does not remove the mark for unsaved changes.
- A save ends the preview of a data set. The file has the document and not the data set.
- The project file keeps comps and variables only when the project writer calls `save_chunks` and
  `load_chunks`.
- Undo restores comps and variables only when the session calls `restore_from`.
