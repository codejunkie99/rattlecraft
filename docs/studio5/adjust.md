# Adjustments (`adjust`)

## Purpose

This area gives adjustment layers and image adjustments the complete Photoshop parameters.
The code is in `rust-engine/src/studio5/adjust/`. Each of the 16 adjustment types has one model.
The model calculates in 32-bit floating point, so 16-bit and 32-bit values keep their precision.

## Commands

A command without parameters uses the default values. A wrong type or a value outside the range
gives an error that names the parameter. A command that fails does not change the document.

### The 16 types

Each type has two commands with the same parameters:

- `layer.newAdjustmentLayer.<type>` adds a layer above the active layer. A selection becomes the
  mask of the layer. Additional parameters: `name` (text) and `clip` (true or false, default false).
- `image.adjustments.<type>` changes the pixels of the active layer. The selection limits the
  change. If the layer has no pixels, the command changes the layer mask.

| Type | Parameters (range, default) |
| --- | --- |
| `brightnessContrast` | `brightness` (-150..150, 0), `contrast` (-100..100, 0), `useLegacy` (false), `auto` (false) |
| `levels` | `inputBlack` (0..253, 0), `gamma` (0.1..9.99, 1), `inputWhite` (2..255, 255), `outputBlack` (0..255, 0), `outputWhite` (0..255, 255). The prefixes `red`, `green` and `blue` give the values of one channel, for example `redGamma`. Also `preset`, `auto` |
| `curves` | `points`, `redPoints`, `greenPoints`, `bluePoints` (2 to 16 pairs `[input, output]`), `pencil`, `redPencil`, `greenPencil`, `bluePencil` (256 values), `shadows`, `midtones`, `highlights` (-100..100, 0), `blackPoint` (0..254, 0), `whitePoint` (1..255, 255), `interpolation` (`natural` or `monotone`, `natural`), `preset`, `auto` |
| `exposure` | `exposure` (-20..20, 0), `offset` (-0.5..0.5, 0), `gamma` (0.01..9.99, 1) |
| `vibrance` | `vibrance` (-100..100, 0), `saturation` (-100..100, 0), `skinProtection` (0..100 %, 50) |
| `hueSaturation` | `hue` (-180..180, 0), `saturation` (-100..100, 0), `lightness` (-100..100, 0), `colorize` (false), `colorizeHue` (0..360, 0), `colorizeSaturation` (0..100, 25), `colorizeLightness` (-100..100, 0). For each of `reds`, `yellows`, `greens`, `cyans`, `blues`, `magentas`: `Hue`, `Saturation`, `Lightness`, `FalloffStart`, `Start`, `End`, `FalloffEnd` (0..360), for example `redsHue`. Also `preset` |
| `colorBalance` | `shadows`, `midtones` and `highlights`, each with `CyanRed`, `MagentaGreen` and `YellowBlue` (-100..100, 0), for example `midtonesCyanRed`; `preserveLuminosity` (true) |
| `blackAndWhite` | `reds` (40), `yellows` (60), `greens` (40), `cyans` (60), `blues` (20), `magentas` (80), each -200..300 %; `tint` (false), `tintColor` (`#e1d3b3`), `auto` (false), `preset` |
| `photoFilter` | `filter` (20 names or `Custom`, `Warming Filter (85)`), `color`, `density` (1..100 %, 25), `preserveLuminosity` (true) |
| `channelMixer` | `red`, `green`, `blue` and `gray`, each with `Red`, `Green`, `Blue` and `Constant` (-200..200 %), for example `redGreen`; `monochrome` (false), `preset` |
| `colorLookup` | `look` (`None` or 16 looks, `None`), `file` (`.cube`, `.3dl`, `.look`), `dither` (false) |
| `invert` | none |
| `posterize` | `levels` (2..255, 4) |
| `threshold` | `level` (1..255, 128) |
| `gradientMap` | `dark` (`#000000`), `light` (`#ffffff`), `stops` (list of `pos`, `color`, `midpoint`), `opacityStops`, `smoothness` (0..100 %, 100), `method` (`classic`, `perceptual`, `linear`; `classic`), `reverse` (false), `dither` (false) |
| `selectiveColor` | `reds`, `yellows`, `greens`, `cyans`, `blues`, `magentas`, `whites`, `neutrals` and `blacks`, each with `Cyan`, `Magenta`, `Yellow` and `Black` (-100..100 %, 0), for example `redsCyan`; `method` (`relative` or `absolute`, `relative`) |

`auto` for Levels and Curves is `off`, `monochromatic`, `perChannel`, `darkLight` or
`brightnessContrast`. It uses `clipShadows` and `clipHighlights` (0..9.99 %, 0.1) and
`snapMidtones` (false). `model` takes the complete model in JSON. The commands also accept the
parameter names of older versions, for example `in_black` and `gamma_x100`.

The result has `type`, `params` (all values), `neutral` and `ignored` (names that no parameter
has). A layer command also gives `layerId`, `index`, `name`, `clipped` and `masked`. An image
command gives `target` (`pixels` or `mask`) and `changedPixels`.

### Commands for adjustment layers

`id` is the layer id. 0 or no `id` means the active layer.

| Command | Parameters | Result |
| --- | --- | --- |
| `layer.adjustment.edit` | `id`, `params` (object with the parameters of the type), `history` (true). Use `history: false` for all steps of one drag: together they are one undo step | The new values |
| `layer.adjustment.get` | `id`, `table` (false) | The values, `model`, and `specs` with the parameter descriptions |
| `layer.adjustment.reset` | `id` | The default values |
| `layer.adjustment.auto` | `id`, `mode` (`brightnessContrast`), `clipShadows`, `clipHighlights`, `snapMidtones` | The calculated values |
| `layer.adjustment.sample` | `id`, `point` (`black`, `gray`, `white`), and `color` or `x` and `y` | The values, `sampled`, `result` |
| `layer.adjustment.clip` | `id`, `on` (the opposite of the present state) | The values |
| `layer.adjustment.viewPrevious` | `id`, `on` (the opposite of the present state) | `showsPrevious` |
| `layer.adjustment.histogram` | `id` | `pixels`, and 256 counts for `luminosity`, `red`, `green`, `blue`; for Curves also 256 values of each curve |
| `layer.adjustment.exportLut` | `id`, `path`, `size` (2..129, 33), `title` | `path`, `size`, `bytes` |
| `layer.adjustment.presets` | `type` (all types) | Names of the built-in and saved presets |
| `layer.adjustment.applyPreset` | `id`, `name` | The new values |
| `layer.adjustment.savePreset` | `id`, `name` | `name`, `type`, `count` |
| `layer.adjustment.deletePreset` | `name`, `type` | `name`, `type`, `count` |
| `layer.adjustment.exportPresets` | `path`, `type` (all types) | `path`, `count` |
| `layer.adjustment.importPresets` | `path` | `imported`, `count` |

### Other image adjustments

Each command makes one undo step, obeys the selection and gives `changedPixels`.

| Command | Parameters (range, default) |
| --- | --- |
| `image.autoTone`, `image.adjustments.autoContrast` | `clipShadows`, `clipHighlights` (0..9.99 %, 0.1) |
| `image.adjustments.autoColor` | The same, and `snapMidtones` (true) |
| `image.adjustments.desaturate` | none |
| `image.adjustments.equalize` | `scope` (`selectedArea` or `entireImage`, `selectedArea`) |
| `image.adjustments.curvesSpline` | none: uses the curves of the Curves editor. With parameters: the same as `curves`, but monotone |
| `image.adjustments.shadowsHighlights` | `shadows` (0..100 %, 35), `shadowTone` (0..100 %, 50), `shadowRadius` (0..2500 px, 30), `highlights` (0..100 %, 0), `highlightTone` (0..100 %, 50), `highlightRadius` (0..2500 px, 30), `colorCorrection` (-100..100, 20), `midtoneContrast` (-100..100, 0), `blackClip`, `whiteClip` (0..50 %, 0.01) |
| `image.adjustments.hdrToning` | `method` (`localAdaptation`, `exposureAndGamma`, `highlightCompression`, `equalizeHistogram`), `radius` (1..500 px, 50), `strength` (0.1..4, 0.5), `gamma` (0.1..9.99, 1), `exposure` (-20..20, 0), `detail` (-300..300 %, 30), `shadow`, `highlight` (-100..100 %, 0), `vibrance` (-100..100 %, 0), `saturation` (-100..100 %, 20), `points` (toning curve) |
| `image.adjustments.matchColor` | `luminance` (1..200, 100), `intensity` (1..200, 100), `fade` (0..100, 0), `neutralize` (false), `sourceLayer` (layer id, 0 = none), `sourceFile` |
| `image.adjustments.replaceColor` | `color` (necessary), `fuzziness` (0..200, 40), `hue` (-180..180, 0), `saturation`, `lightness` (-100..100, 0) |
| `image.adjustments.colorGrading` | `shadow`, `midtone`, `highlight` and `global`, each with `Hue` (0..360, 0), `Saturation` (0..100 %, 0) and `Luminance` (-100..100 %, 0), for example `shadowHue`; `blending` (0..100 %, 50), `balance` (-100..100 %, 0) |
| `image.adjustments.dehaze`, `clarity`, `texture` | `amount` (-100..100 %, 25) |

`gradientMapDialog` and `selectiveColorDialog` stay in the base catalog, because they only open a
window.

## Session state

`session.v5.adjust` keeps one entry for each adjustment layer, by layer id: the model, the
prepared tables, the model before the last edit, and the simplified values.

- `adjustment_for(id)` gives the prepared adjustment (`Arc<dyn PixelAdjustment>`).
- `adjustment_for_layer(&layer)` does the same, but gives `None` if other code changed
  `Layer.adjustment` after the last edit. Then the new simplified values win.
- A layer without an entry uses `Layer.adjustment` and keeps its old look.
- `Layer.adjustment` always gets the nearest simplified values.
- Saved presets are an application setting. Undo and a new document do not change them.

`PixelAdjustment` has functions for one color, for a row of floating point values, for a row in
linear light, and for a row of bytes. Only the function for bytes adds the dither noise.

The user interface can use these functions: `Curve::sample` (256 values), `Curve::eval`,
`Curve::hit_test`, `insert_point`, `move_point`, `remove_point`, `draw_pencil`, `Gradient::bar`,
`hit_color`, `hit_opacity`, `insert_color`, `move_color`, `Histogram::new`,
`layers::input_histogram` and `pixels::layer_histogram`.

## File formats

- Project file: the chunk `layers.json` with the version 1 and the models of all layers. A lookup
  table is in the model as compressed floating point values.
- Presets: a JSON file with the key `rattlecraftAdjustmentPresets` (version 1) and the list
  `presets`.
- Lookup tables, read: `.cube` with 1D tables (up to 65536 values) and 3D tables (up to 256³),
  `DOMAIN_MIN` and `DOMAIN_MAX`; `.3dl`; `.look`. Damaged files and wrong sizes give an error.
- Lookup tables, write: `.cube` with 2 to 129 grid points.

## Checks

These tests ran in this area:

- Curves, gradients, lookup tables and tone functions: 33 tests passed.
- All tests of this area ran once in the complete engine. Four of them failed, and they did not
  run again after the corrections:
  - Auto Contrast changed the color of an image with one tone. This was an error in the code.
  - Each step of a drag made its own undo step. Now the complete drag is one step.
  - The limit for the first step of a gamma curve at the black point was smaller than the exact
    result for Exposure (0.00057 in double precision). The limit for Levels and Exposure is now
    0.00098.
  - One test put high-precision pixels into the document without their 8-bit copy.

The tests include known answers for all 16 types, neutral values that change nothing, equal
results of the byte and floating point functions within 0.5/255 (1/255 with dither), monotonic
curves, JSON round trips, and damaged lookup tables.

No comparison with other programs ran.

## Performance

There are no measured times yet. The test `performance_1920x1080` measures all adjustments:

`cargo test --release --lib studio5::adjust::tests::performance -- --ignored --nocapture`

## Limits

- The compositor shows the complete models only after it calls `adjustment_for_layer`. Before
  that, a layer shows its simplified values.
- All steps of a drag are one undo step until another command makes a step. The user interface
  must call `session.end_merge()` at the end of a drag. If not, two drags of the same layer that
  follow each other are one step.
- The formulas come from public descriptions, and some of them are approximations. The results can be different from
  Photoshop by some levels. This applies mostly to Vibrance, Color Balance, Photo Filter,
  Selective Color, Black & White, Shadows/Highlights and HDR Toning.
- Shadows/Highlights, HDR Toning, Match Color, Replace Color, Color Grading, Dehaze, Clarity and
  Texture clip luminosity above 1 in documents with 32 bits per channel.
- The 16 looks are formulas of this program. They are not the tables of Photoshop.
- Match Color does not have the options to ignore the selection or to load and save statistics.
- Replace Color has one color sample and no localized clusters.
- A `.look` file that has a mask or only grading steps gives an error. ICC device links are not
  readable.
