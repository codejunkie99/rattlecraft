# Pen input and brush engine (`stylus`)

## Purpose

This area reads the data of a pen and paints strokes. It has the pressure curve, the smoothing, the paint symmetry, the brush settings, the brush library and the brush files.

The code is in `rust-engine/src/studio5/stylus/`.

## Commands

A parameter without a value keeps its default value. `brush.settings` and `paint.stroke` change only the settings that the call names.

| Command | Parameters | Result |
| --- | --- | --- |
| `paint.stroke` | See "Parameters of a stroke" | `samples`, `dabs`, `length`, `changed`, `rect` |
| `paint.replay` | `path` (default: the strokes of this session). Other stroke parameters replace the recorded values. | `strokes`, `reports` |
| `paint.record` | `action`: `toggle` (default), `start`, `stop`, `clear` | `recording`, `strokes` |
| `paint.saveRecording` | `path` (default `pen-recording.jsonl`) | `path`, `bytes`, `strokes`, `samples` |
| `paint.penInfo` | `path` (default: the strokes of this session) | `total` and `strokes` with sample rate, intervals, pressure range, latency, speed and jitter |
| `paint.symmetry` | `mode`: `off`, `vertical`, `horizontal`, `dual`, `diagonal`, `circular`, `spiral`, `parallelLines`, `radial`, `mandala`. `count`: radial and spiral 2 to 12, mandala 3 to 10, parallel lines 1 to 8. `center` [x, y] or `centerX` and `centerY` in pixels, or `centerPercentX` and `centerPercentY` (-100 to 200, 50 is the middle). `angle` -360 to 360. `distance` 0 to 100000 (0 is automatic). `spiralScale` 10 to 200 (82). `resetCenter` | `symmetry`, `copies`, `center`, `guides` |
| `paint.pressureCurve` | `preset`: `linear`, `soft`, `firm`, `s`, `off`. Or `points`: 2 to 16 pairs [input, output] from 0 to 1, with `name` | `name`, `points`, 11 values of the curve |
| `paint.calibratePressure` | `path` (default: the strokes of this session) | As `paint.pressureCurve` |
| `paint.sharpenTip` | `brush` (default: the current brush) | `brush`, `sharpened` |
| `brush.list` | None | `count`, `current`, `groups` |
| `brush.select` | `brush` (necessary) | `brush` with all settings |
| `brush.settings` | `size` 0.1 to 5000, `hardness`, `opacity`, `flow`, `smoothing` 0 to 100, `angle` -360 to 360, `roundness` 1 to 100, `spacing` 1 to 1000, `mode`, `noise`, `wetEdges`, `buildUp`, `protectTexture`, and the sections below | `brush` with all settings |
| `brush.new` | `name`, `group` (`My Brushes`), `settings` | `name`, `group`, `count`, `brush` |
| `brush.define` | `name`, `group`, `spacing` (25). The dark pixels of the active layer in the selection become the tip. | As `brush.new` |
| `brush.delete` | `brush` | `deleted`, `count` |
| `brush.rename` | `brush`, `name` | `name` |
| `brush.move` | `brush`, `group`, `index` (default: the end) | `brush`, `group` |
| `brush.newGroup` | `group` | `group`, `groups` |
| `brush.renameGroup` | `group`, `name` | `group` |
| `brush.deleteGroup` | `group` | `group`, `deleted` |
| `brush.import` | `path` (necessary), `group` | `imported`, `names`, `count`, `warnings` |
| `brush.export` | `path` (default `brushes.abr`; the extension `json` keeps all settings), `brush` or `group` (default: all brushes) | `path`, `bytes`, `brushes`, `warnings` |
| `brush.preview` | `brush`, `path` (default `brush-preview.png`), `width` 8 to 4096 (320), `height` 8 to 4096 (96) | `brush`, `path`, `width`, `height`, `bytes` |
| `brush.reset` | None | `count` |
| `view.cycleSymmetry` | None | `ok`, `mode` |
| `view.cyclePressureCurve` | None | `ok`, `mode` |
| `presets.exportAbr` | `path` (default `rattlecraft.abr`), `group` | `ok`, `path`, `bytes`, `brushes`, `warnings` |

### Parameters of a stroke

- `points` (necessary): a list. Each point is [x, y], [x, y, pressure], [x, y, pressure, time] or an object with `x`, `y`, `pressure`, `tiltX`, `tiltY`, `azimuth`, `altitude`, `twist`, `tangentialPressure`, `time`, `received`, `buttons`, `eraser`, `pointer`, `hover`, `palm`. Text such as `10,10 200,80,0.5` is also possible. If no point has a time, the interval is 8 ms.
- `brush`: a preset name, or an object with settings. The object can have `preset` as its base. The default is the current brush.
- `size`, `hardness`, `opacity`, `flow`, `spacing`, `mode`, `smoothing`, `angle`, `roundness`: as `brush.settings`. `hardness` changes only a round tip.
- `tool`: `brush`, `pencil`, `eraser`. The default is `eraser` if the first point has `eraser`, or else `brush`.
- `target`: `layer` (default), `layerMask`, `channel` (with the number `channel`), `selection`, `red`, `green`, `blue`.
- `color`, `background`: the default values are the foreground and the background color.
- `symmetry`: a mode or an object as in `paint.symmetry`. The default is the current symmetry.
- `seed`: 0 to 4294967295 (1). The same seed gives the same random values.
- `interpolation`: `curve` (default) or `linear`. `mousePressure`: `constant` (default) or `velocity`. `zoom`: 0.01 to 64 (1).

### Sections of a brush

A section that the JSON object names is on, unless it has `"enabled": false`.

- `tip`: `type` is `round` (`hardness`), `sampled` (`images`, `ranks`), `bristle` (`shape`, `bristles`, `length`, `thickness`, `stiffness`) or `erodible` (`shape`, `softness`).
- `shape`: `size`, `angle`, `roundness` (each with `control`, `fadeSteps`, `jitter`, `minimum`), `tiltScale`, `flipXJitter`, `flipYJitter`, `projection`.
- `scatter`: `amount`, `control`, `fadeSteps`, `bothAxes`, `count`, `countDynamics`.
- `texture`: `pattern` (a name or an image), `invert`, `scale`, `brightness`, `contrast`, `eachTip`, `mode`, `depth`, `depthDynamics`.
- `dual`: `tip`, `mode`, `size`, `angle`, `roundness`, `flipX`, `flipY`, `spacing`, `flip`, `scatter`, `bothAxes`, `count`, `countDynamics`.
- `color`: `perTip`, `foregroundBackground`, `hue`, `saturation`, `brightness`, `purity`.
- `transfer`: `opacity`, `flow`, `wetness`, `mix`.
- `pose`: `tiltX`, `tiltY`, `rotation`, `pressure` and `overrideTiltX`, `overrideTiltY`, `overrideRotation`, `overridePressure`.
- `mixer`: `wet`, `load`, `mix`.
- `smoothing`: a number, or `amount`, `pulledString`, `catchUp`, `catchUpEnd`, `adjustForZoom`.

The values of `control` are `off`, `fade`, `penPressure`, `penTilt`, `stylusWheel`, `rotation`, `initialDirection`, `direction` and `initialRotation`.

## Session state

The state is `session.v5.stylus`. All values are settings of the application. They stay on undo and on a new document. Only the centre of the symmetry goes back to the middle on a new document.

- `library()`, `set_library()`, `reset_library()`: the groups and brushes.
- `brush()`, `set_brush()`, `select()`: the current brush. `select()` obeys "protect texture".
- `curve()`, `set_curve()`: the pressure curve.
- `symmetry`: call `guides(width, height)` for the lines on the canvas.
- `mouse`, `recording_on`, `recording`, `wear`.

The user interface paints with `stroke::Stroke`:

1. `Stroke::begin(session, brush, options)`. Set `live: true` in the options to show the stroke up to the last sample. `predict_ms` adds a prediction.
2. `add(session, samples)` gives the changed rectangle of the document.
3. `finish(session)` makes one step in the history. `cancel(session)` restores the document.

### Documents with 16 and 32 bits

- `begin` puts a working copy of the layer in `session.v5.deep.layers`. Each call of `add` paints in this copy with float values, so the canvas shows the dabs at once. `Layer.pixels` gets the rounded values.
- `finish` and `cancel` put the old entry back. `finish` does this before `push_history`, so the history has the exact old values. Then it stores the painted copy.
- A pixel without paint keeps its exact value. In a 16-bit document, a pixel with paint gets the nearest 16-bit value.
- All modes, the paint on one color channel and the mixer brush calculate with float values. The other blend modes use `compositor::math::blend_color`, so a small difference from the result in an 8-bit document is possible.
- Masks, alpha channels and the selection have 8 bits in all documents.
- The retouch tools do not use this stroke. They have their own canvas in `retouch/canvas.rs`.

`preview::stroke_preview(brush, width, height, color, background)` and `preview::tip_preview(brush, side)` make images for a brush panel.

Other tools use `dabs::Dabs`: `push(samples)`, `finish()`, then the iterator gives each `Dab` with position, size, angle, opacity and flow. `mask(dab, clip)` gives the coverage of a dab.

## File formats

- ABR: the program reads versions 1, 2, 6, 7, 9 and 10 with 8 and 16 bits, raw and RLE data, and the blocks `samp`, `patt`, `desc` and `phry`. It writes version 6 with `samp`, `patt` and `desc`. A file without a readable brush gives an error.
- GIMP: `.gbr` versions 1 and 2, `.gih`, and `.vbr` versions 1.0 and 1.5.
- JSON: `{"rattlecraftBrushes": 1, "groups": [...]}` keeps all settings and images.
- Pen recording: JSON lines. The first line is `{"rattlecraftPen": 1, "width": w, "height": h}`. A line with `stroke` starts a stroke. Each other line is one sample.

The built-in library has 56 brushes and 10 patterns. Formulas draw all of them.

## Checks

- The first complete test run (2026-12-21) had 4 failures in this area. The corrections are: the pattern Wood repeats without a seam, a flat bristle tip keeps a small width, the changed rectangle of a stroke does not contain the live preview, and one test uses the correct end of the soft edge.
- After the corrections, a small separate program ran the 53 tests of the parts that do not need a session: pen data, pressure curve, symmetry, brush settings, tips, dabs and library. All passed.
- The same program painted one stroke with each of the 56 brushes. The pixels and the changed rectangle did not depend on the split into calls or on the live preview. In 16-bit and 32-bit layers, the pixels outside the paint kept their exact values.
- The complete test run of the merged engine includes all tests of this area. The result is in the [test report](../TEST_REPORT.md).
- No file from a different program was read. The ABR layout comes from the public description of the format.

Two tests do not run by default. `contact_sheet` writes a picture of all brushes to the file in `STYLUS_SHEET`. `stroke_speed` measures the time for each input batch.

## Performance

Not measured. The targets are 1 ms for a 60 px round brush and 8 ms for a 500 px soft brush, for each input batch of 8 ms at 1920 x 1080. Run `stroke_speed` with `--release` to measure them.

## Limits

- An ABR file has one image for each brush. The export keeps only the first image of a brush with several images.
- The export to ABR saves a bristle tip or an erodible tip as an image. It does not save the wet paint of the mixer. The command gives a warning.
- The import from ABR replaces the bristle and erodible tips of other programs with a round tip and gives a warning.
- The numbers for the controls "initial direction", "direction", "initial rotation" and "rotation" in ABR files were not checked with a real file.
- The program does not use the colors of a GIMP brush, only the transparency.
- Undo does not restore an alpha channel, because the history does not contain the alpha channels.
- The dialog of a command shows fixed default values, not the values of the current brush.
