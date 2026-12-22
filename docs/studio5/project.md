# Project: undo, files, clipboard and flat export

## Purpose

This area is the core of the session. It has these functions:

- undo and redo with the complete document state
- commands that change nothing when they fail
- a live preview for dialogs
- the `.rcraft` project file with all document data
- automatic recovery files
- copy, cut and paste
- the export of flat image files

The code is in `rust-engine/src/studio5/project/`. `rust-engine/src/session.rs` contains the session fields and the base commands that no area implements again.

## Commands

A parameter without a default is mandatory. All commands return a JSON object.

### History

| Command | Parameters | Result |
|---|---|---|
| `edit.undo`, `edit.redo`, `edit.toggleLastState` | none | `ok` (false when there is no step), `index`, `label` |
| `history.goto` | `index` 0 to 1048576, default 0 | `index`, `label` |
| `history.list` | none | `index`, `states`, `snapshots`, `maxSteps`, `memoryMb`, `memoryUsedBytes` |
| `history.newSnapshot` | `name`, default "Snapshot N" | `id`, `name` |
| `history.restoreSnapshot` | `id`, default 0 (the newest) | `id` |
| `history.deleteSnapshot` | `id`, default 0 (the newest) | `id`, `count` |
| `history.clear` | none | `removed` |
| `history.newDocumentFromState` | `index`, default -1 (the current state); `snapshot`, default 0 (use `index`) | `title`, `width`, `height`, `layers` |
| `history.setLimits` | `maxSteps` 1 to 1000, default: no change (first value 50); `memoryMb` 1 to 1048576, default: no change (first value 1024) | `maxSteps`, `memoryMb` |

### Files

| Command | Parameters | Result |
|---|---|---|
| `file.new` | `width` 1 to 16384, default 1280; `height` 1 to 16384, default 720; `bg` transparent, white, black, backgroundColor or a color, default transparent; `ppi` 1 to 9600, default 72; `title`, default "Untitled.rcraft" | `width`, `height`, `ppi`, `title` |
| `file.open` | `path` | `title`, `path`, `width`, `height`, `layers`, `warnings` |
| `file.save` | `path`, default: the file of the document; `quality` 1 to 100, default 92 | `path`, `bytes`, `format`, `complete`, `warning` |
| `file.revert` | none | the same as `file.open` |
| `file.export.exportAs` | `format` png, jpg, webp, bmp, tga, tiff, qoi, ppm, pdf, psd or rcraft, default png; `quality` 1 to 100, default 92; `scale` 1 to 1600 percent, default 100; `matte` color, default white; `resampling` bicubic, bilinear, nearest or lanczos, default bicubic; `embedProfile`, default true; `path`, default: the title in the default output directory | `path`, `bytes`, `format`, `width`, `height` |
| `file.export.quickExportAsPng` | `path` and the parameters of `file.export.exportAs` | the same as `file.export.exportAs` |
| `file.autosave` | `path`, default: the recovery file of the document | `path`, `bytes` |
| `file.restoreAutosave` | `path`, default: the recovery file of the document | `path`, `w`, `h`, `layers`, `warnings` |
| `file.recovery.list` | none | `directory`, `count`, `files` |
| `file.recovery.restore` | `path` | `title`, `width`, `height`, `layers`, `warnings` |
| `file.recovery.discard` | `path` | `path` |

### Clipboard

| Command | Parameters | Result |
|---|---|---|
| `edit.copy`, `edit.copyMerged`, `edit.cut` | none | `x`, `y`, `width`, `height` of the copied pixels |
| `edit.clear` | none | `layerId` |
| `edit.paste`, `edit.pasteInPlace`, `edit.pasteInto`, `edit.pasteOutside` | none | `layerId`, `x`, `y`, `width`, `height` |
| `edit.fade` | `opacity` 0 to 100, default 50; `mode` blend mode name, default Normal | `step`, `layerId`, `opacity`, `mode` |

## Rules of the history

- `session.past[i]` contains the state before step `i` and the label of the step. `session.past.len()` is the index of the current state in `session.history_labels`.
- A state contains the document, all sidecar fields and the state of all areas. It does not contain application settings, colors and view settings.
- `StudioSession::dispatch` copies the state before each command. If the command returns an error or panics, the session restores this copy.
- A command makes at most one undo step. Commands that run in an action are one step together.
- If a command changes the document but does not call `push_history`, the session adds the step. The label is the menu label of the command.
- In a command, `push_history` only marks the step. The session adds the step when the command ends. Thus the length of `past` does not change while the command runs.
- A change of only the active layer makes no step.
- Undo while a preview is open only cancels the preview.
- `file.revert`, `file.restoreAutosave` and `history.restoreSnapshot` are normal steps. `file.open`, `file.new`, `file.recovery.restore` and `history.newDocumentFromState` start a new history.
- When a limit is exceeded, the session removes the oldest steps. One step always stays.

## Session state

### Fields

- `past`, `future`: the steps (`HistoryEntry`, public field `label`)
- `history_labels: Vec<String>`: the names of all states for the history panel
- `history: History`: `max_steps()`, `memory_budget()`, `memory_used()`, `snapshots()`, `is_previewing()`
- `clipboard: Option<Clipboard>`: a public type that can move to the session of another document
- `v5.project.open_warnings`: problems that the last open of a project file found

### Functions for the user interface

| Function | Use |
|---|---|
| `begin_preview()` | Call it when a dialog opens. |
| `preview(id, &params) -> Result<Value, String>` | Runs a command from the state at `begin_preview`. The history does not change. |
| `commit_preview(label) -> bool` | Keeps the last preview as one undo step. An empty label gives the name of the command. |
| `cancel_preview() -> bool` | Restores the exact state at `begin_preview`. |
| `dispatch(id, &params)` | Runs a command as a transaction. |
| `dispatch_merged(id, &params, key)` | Runs a command as a part of a series. The series is one undo step. |
| `push_history(label)`, `push_history_merged(label, key)`, `end_merge()` | Undo steps for direct changes, for example a brush stroke or a drag of a slider. |
| `transaction(label, f)` | Combines several changes in one undo step. An error restores the state. |
| `without_change(f)` | Runs `f` and restores the state after it. |
| `undo()`, `redo()`, `can_undo()`, `can_redo()`, `jump_to_history(index)`, `toggle_last_state()`, `clear_history()` | History navigation. |
| `new_snapshot(name) -> u64`, `restore_snapshot(id)`, `delete_snapshot(id)` | Named snapshots. |
| `state_layer_pixels(StateRef, layer_id) -> Result<Surface, String>` | The pixels of an old state for a history brush, in the coordinates of the layer. |
| `state_composite(StateRef)`, `session_from_state(StateRef)` | The flat image of an old state, and a new session for a new tab. |
| `set_history_limits(steps, bytes)` | Limits of the history. |
| `revision() -> u64`, `changed_since(revision) -> bool`, `touch()` | The counter changes with each change of the document. Call `touch` after a direct change of the fields. |
| `layer_by_id(id)`, `layer_by_id_mut(id)` | Finds a layer. |
| `open_path(path)`, `open_bytes(name, bytes, path)`, `save_document(path, &params)`, `save_path(path, &params)`, `encode_document(&request)` | Files. |
| `autosave() -> Result<PathBuf, String>`, `recovery_files()`, `restore_recovery(path)`, `discard_recovery(path)` | Recovery files. |
| `can_edit_pixels()` | False when the active layer has no pixels or is locked. |

`studio5::project::export::flat_pixels(session, &request)` gives the pixels of a flat export. `studio5::project::clipboard::Clipboard` has `from_surface`, `from_image_bytes` and `to_png` for the clipboard of the operating system.

## Connection to the other areas

| Event | Call |
|---|---|
| A command, a transaction or a preview changed the document; undo, redo, jump, restore of a snapshot, open | `deep::sync` |
| The same events, when a layer with vector data is gone or a vector mask is missing; each open | `vector::refresh` |
| The outermost command was successful | `automate::record`, but not for undo, redo and the `history.` commands |
| `file.new` | `color::tag_new_document` |
| `add_type_layer`, `rerasterize_type_layer` | `typography::redraw` |
| `convert_mode`, `set_bit_depth` | The commands `image.mode.*` of the deep area |
| `mode_badge` | `deep::badge` |
| `export_pdf_print` | `print::commands::request` and `print::output::pdf` |

A command that changed nothing does not call `deep::sync`, because this function also writes the mode fields of the document. When `deep::sync` or `vector::refresh` fails after a command, the result of the command stays.

The project file stores the blocks of all areas from `save_chunks`. When it opens, each area gets its blocks separately, so damaged data of one area does not stop the others.

## File formats

### Project file (`.rcraft`)

The file starts with the base data: the format `RCRF` version 1. The reader of the first program version reads this part and ignores the bytes after it. The trailer follows. All numbers are little-endian.

| Part | Content |
|---|---|
| Trailer header (32 bytes) | `RCRFTRLR`, u32 version (1), u32 number of blocks, u64 length of the base data, u32 CRC-32 of the base data, u32 CRC-32 of the 28 bytes before it |
| Block (32 bytes, then name and data) | `CHNK`, u16 length of the name, u16 method (0 = stored, 1 = zlib), u64 length of the content, u64 length of the stored data, u32 CRC-32 of the stored data, u32 CRC-32 of the 28 bytes before it and the name, name in UTF-8, stored data |
| End (12 bytes) | `TEND`, u32 number of blocks, u32 CRC-32 of the 8 bytes before it |

Names of the blocks:

- `meta`, `document`, `sidecars`, `cursor`, `view`: JSON
- `moreLayers`: the layers after layer 1024, because an old reader refuses more layers
- `selection`, `alpha/<index>`, `vectorMask/<layer id>`: u32 width, u32 height, 8-bit mask
- `smartObject/<layer id>`: u32 width, u32 height, RGBA pixels
- `hdr/<layer id>`: 32-bit floating point values
- `v5/<area>/<name>`: the data of `AreaState::save_chunks`
- `recovery`: JSON with `title`, `path` and `savedAt`, only in recovery files

A damaged block gives a warning, and the reader reads all other blocks. The reader keeps blocks with unknown names, and the next save writes them again.

### Recovery files

The name is `rattlecraft-recovery-<process id>-<number>.rcraft`. The directory is the directory of `session.autosave_path`. A confined session uses its default output directory. The session deletes the file after a normal save. A restored copy gets the number of the process that restored it. The open contents of a smart object have their own file, so the copy of the outer document stays complete. `discard_own_recovery()` deletes all copies of a document that the user closes. The window closes without a question, so the application writes a copy of each document with changes when it ends.

### Flat files

JPEG, BMP, PPM and PDF have no transparency. The export puts the image on the matte color. BMP files have 24 bits for each pixel. A PDF file has one page with the size of the image at the resolution of the document.

## Checks

There are no test results yet. The project has these tests:

| Test module | Content |
|---|---|
| `tiles` | Exact copies for all shapes, shared tiles, exact memory count, NaN values |
| `wire` | JSON of all sidecar data, exact numbers |
| `container` | Same bytes as the first writer, truncation at each length, a change of each byte, false lengths |
| `resample`, `export` | Flat colors, known values, transparent borders, matte color, size limits, structure of the PDF file |
| `tools` | Selection in document coordinates, locked layers |
| `tests` | Undo of all sidecar data, transactions, merged steps, limits, snapshots, preview, clipboard, fade, project files, recovery files |
| `sweep` | Each command of `command_catalog()` with empty parameters on 7 documents |
| `edit` | Soft selection, locked transparency, errors |

The sweep test finds new commands automatically and prints the command id of each problem. The constant `NO_UNDO_STEP` contains the exceptions and their reasons.

To check the files with other programs, set `RATTLECRAFT_SAMPLES` to a directory and run the ignored test `write_samples`. It writes one file for each format and one project file.

## Performance

There are no measured values yet. The ignored test `studio5::project::bench::measure` prints them. Run it in a release build:

```
cargo test --release --lib studio5::project::bench::measure -- --ignored --nocapture
```

It measures 10 layers of 1920 x 1080 pixels: the time of `push_history`, undo, redo, save and open, and the memory of 50 small brush dabs.

## Limits

- Each command copies the state before it starts. The copy compares all pixels with the last copy, so the time of a command includes one comparison of the complete document.
- A setting of the application makes no step, also when the project file stores it. The session asks: does undo change the data of this area? `AreaState::restore_from` gives the answer. Examples are the page setup, the paint symmetry, the ruler settings and the guide presets.
- The state of an area takes part in the check for changes only through `AreaState::save_chunks`. If an area changes other state and does not call `push_history`, the command makes no step.
- A command that fails restores the document, the history and the state of all areas. It does not restore the lists of the application: swatches, gradients, patterns, brushes, plugins and actions. The sweep test checks these lists.
- Undo does not change colors, view settings, playback and the clipboard.
- `edit.fade` works only when the last step changed the pixels of the active layer.
- `scale` works only with flat image formats.
- Actions can play other actions to a depth of 16. A deeper action stops with an error, and the
  document does not change. Other commands can run in each other to the same depth.
- If another area implements `Area::save` for a flat format, this area must use `export::flat_pixels` to support `scale`, `resampling` and `matte`.
- `embedProfile` goes to `Area::after_encode` in `SaveRequest::params`. The color area reads it there.
- The autosave function returns an error while a preview is open.
