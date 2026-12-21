# Photo area

## Purpose

This area joins photos and develops them. It contains the Camera Raw filter, lens correction, raw files, panorama, layer alignment, layer blending, HDR merge and focus stack. The code is in `rust-engine/src/studio5/photo/`.

## Commands

Each command uses its default values when a parameter is absent. An unknown value gives an error that names the parameter.

| Command | Parameters (range, default) | Result |
| --- | --- | --- |
| `filter.cameraRaw` | See "Camera Raw settings". Without parameters, the command only returns `ui_action`. | `changed`, `settings`, `uprightLines`, `unknownParameters` |
| `photo.autoSettings` | The same settings | `settings` with the automatic values. The pixels do not change. |
| `filter.lensCorrection` | `profile` (name), `removeDistortion`, `removeVignette`, `vertical`, `horizontal` (-100 to 100, 0), `rotate` (-45 to 45, 0), `removeCa` (false), `fillFrame` (true). Values of a lens without a profile, and the name for a new profile: `projection`, `focal`, `saveAs` | `profile`, `profiles` (number) |
| `photo.lensProfiles` | `add` (a profile object), `remove` (name), `import` (path), `export` (path) | `count`, `profiles`, `path` |
| `image.panoramaStitch` | `projection` (`auto`, `perspective`, `cylindrical`, `spherical`, `collage`, `reposition`; `auto`), `blend` (true), `exposure` (true), `vignette` (false), `crop` (false), `fill` (false), `output` (`merged`, `layers`; `merged`), `focal` (0 to 3000 mm, 0 = automatic) | `w`, `h`, `images`, `unused`, `projection`, `error` in pixels, `focal35`, `viewAngle`, `transparentPixels`, `layers`, `filled` |
| `edit.autoAlignLayers` | `projection` and `focal` as above, `reference` (layer id) | `aligned`, `unused`, `reference`, `error`, `method` |
| `edit.autoBlendLayers` | `mode` (`auto`, `panorama`, `stack`; `auto`), `seamless` (true) | `mode`, `layers` |
| `image.hdrMerge` | `method` (`radiance`, `fusion`; `radiance`), `tone` (`reinhard`, `drago`, `durand`, `localLaplacian`; `reinhard`), `align` (true), `deghost` (`none`, `low`, `medium`, `high`; `medium`), `response` (`srgb`, `estimate`; `srgb`), `exposures` (list of stops), `times` (list of seconds) | `layers`, `w`, `h`, `exposures`, `exposureSource`, `reference`, `largestShift`, `bitDepth`, `peak`, `dynamicRange`, `radianceLayer`, `toneLayer` |
| `image.focusStack` | `align` (true), `smoothing` (0 to 100, 50), `output` (`merged`, `layers`; `merged`) | `layers`, `parts`, `scales`, `layer` |
| `file.openRaw` | `path` (necessary), `ev` (-10 to 10, 0), `warmth` (-100 to 100, 0), `demosaic` (`auto`, `bilinear`, `malvar`; `auto`), `hotPixels` (true), `recoverHighlights` (true), `settings` (Camera Raw settings) | `w`, `h`, `bitDepth`, `camera`, `sensor`, `sampleBits`, `compression`, `temperature`, `baselineExposure`, `repairedPixels` |

The commands for several photos accept `paths` (a list of files) or `layers` (a list of layer ids). Without them, the commands use all visible pixel layers. `edit.autoAlignLayers` and `edit.autoBlendLayers` change layers, so they do not accept `paths`.

### Decisions

- `image.hdrMerge` makes a 32-bit document with two layers. The lower layer contains the radiance. The upper layer contains the tone-mapped image with 8 bits. The 8-bit copy of a deep layer is always its plain conversion, so the tone-mapped image is a separate layer. Hide the upper layer before you export the radiance.
- The old behavior of `image.hdrMerge` is `method: "fusion"`, which adds one layer.
- A command with layers has an undo step. A command with `paths` replaces the document, as for an opened file.
- With `output: "layers"`, the pixels inside each mask have the blended colors. Thus the layers show the same picture as one merged layer.
- The operator `durand` uses a guided filter in place of a bilateral filter.

## Camera Raw settings

| Parameter | Range | Default |
| --- | --- | --- |
| `temperature` | -100 to 100 | 0 |
| `tint` | -100 to 100 | 0 |
| `exposure` | -5 to 5 | 0 |
| `contrast` | -100 to 100 | 0 |
| `highlights` | -100 to 100 | 0 |
| `shadows` | -100 to 100 | 0 |
| `whites` | -100 to 100 | 0 |
| `blacks` | -100 to 100 | 0 |
| `texture` | -100 to 100 | 0 |
| `clarity` | -100 to 100 | 0 |
| `dehaze` | -100 to 100 | 0 |
| `vibrance` | -100 to 100 | 0 |
| `saturation` | -100 to 100 | 0 |
| `curveShadows` | -100 to 100 | 0 |
| `curveDarks` | -100 to 100 | 0 |
| `curveLights` | -100 to 100 | 0 |
| `curveHighlights` | -100 to 100 | 0 |
| `curveSplitShadows` | 10 to 70 | 25 |
| `curveSplitMidtones` | 20 to 80 | 50 |
| `curveSplitHighlights` | 30 to 90 | 75 |
| `hueRed` | -100 to 100 | 0 |
| `hueOrange` | -100 to 100 | 0 |
| `hueYellow` | -100 to 100 | 0 |
| `hueGreen` | -100 to 100 | 0 |
| `hueAqua` | -100 to 100 | 0 |
| `hueBlue` | -100 to 100 | 0 |
| `huePurple` | -100 to 100 | 0 |
| `hueMagenta` | -100 to 100 | 0 |
| `saturationRed` | -100 to 100 | 0 |
| `saturationOrange` | -100 to 100 | 0 |
| `saturationYellow` | -100 to 100 | 0 |
| `saturationGreen` | -100 to 100 | 0 |
| `saturationAqua` | -100 to 100 | 0 |
| `saturationBlue` | -100 to 100 | 0 |
| `saturationPurple` | -100 to 100 | 0 |
| `saturationMagenta` | -100 to 100 | 0 |
| `luminanceRed` | -100 to 100 | 0 |
| `luminanceOrange` | -100 to 100 | 0 |
| `luminanceYellow` | -100 to 100 | 0 |
| `luminanceGreen` | -100 to 100 | 0 |
| `luminanceAqua` | -100 to 100 | 0 |
| `luminanceBlue` | -100 to 100 | 0 |
| `luminancePurple` | -100 to 100 | 0 |
| `luminanceMagenta` | -100 to 100 | 0 |
| `grayRed` | -100 to 100 | 0 |
| `grayOrange` | -100 to 100 | 0 |
| `grayYellow` | -100 to 100 | 0 |
| `grayGreen` | -100 to 100 | 0 |
| `grayAqua` | -100 to 100 | 0 |
| `grayBlue` | -100 to 100 | 0 |
| `grayPurple` | -100 to 100 | 0 |
| `grayMagenta` | -100 to 100 | 0 |
| `gradeShadowsHue` | 0 to 360 | 0 |
| `gradeShadowsSaturation` | 0 to 100 | 0 |
| `gradeShadowsLuminance` | -100 to 100 | 0 |
| `gradeMidtonesHue` | 0 to 360 | 0 |
| `gradeMidtonesSaturation` | 0 to 100 | 0 |
| `gradeMidtonesLuminance` | -100 to 100 | 0 |
| `gradeHighlightsHue` | 0 to 360 | 0 |
| `gradeHighlightsSaturation` | 0 to 100 | 0 |
| `gradeHighlightsLuminance` | -100 to 100 | 0 |
| `gradeGlobalHue` | 0 to 360 | 0 |
| `gradeGlobalSaturation` | 0 to 100 | 0 |
| `gradeGlobalLuminance` | -100 to 100 | 0 |
| `gradeBlending` | 0 to 100 | 50 |
| `gradeBalance` | -100 to 100 | 0 |
| `sharpenAmount` | 0 to 150 | 0 |
| `sharpenRadius` | 0.5 to 3 | 1 |
| `sharpenDetail` | 0 to 100 | 25 |
| `sharpenMasking` | 0 to 100 | 0 |
| `noiseLuminance` | 0 to 100 | 0 |
| `noiseDetail` | 0 to 100 | 50 |
| `noiseContrast` | 0 to 100 | 0 |
| `noiseColor` | 0 to 100 | 0 |
| `noiseColorDetail` | 0 to 100 | 50 |
| `lensDistortion` | -100 to 100 | 0 |
| `lensVignette` | -100 to 100 | 0 |
| `lensVignetteMidpoint` | 0 to 100 | 50 |
| `caRedCyan` | -100 to 100 | 0 |
| `caBlueYellow` | -100 to 100 | 0 |
| `defringePurple` | 0 to 20 | 0 |
| `defringePurpleHue` | 230 to 340 | 285 |
| `defringeGreen` | 0 to 20 | 0 |
| `defringeGreenHue` | 60 to 200 | 120 |
| `transformVertical` | -100 to 100 | 0 |
| `transformHorizontal` | -100 to 100 | 0 |
| `transformRotate` | -45 to 45 | 0 |
| `transformAspect` | -100 to 100 | 0 |
| `transformScale` | 50 to 150 | 100 |
| `transformX` | -100 to 100 | 0 |
| `transformY` | -100 to 100 | 0 |
| `grainAmount` | 0 to 100 | 0 |
| `grainSize` | 0 to 100 | 25 |
| `grainRoughness` | 0 to 100 | 50 |
| `vignetteAmount` | -100 to 100 | 0 |
| `vignetteMidpoint` | 0 to 100 | 50 |
| `vignetteRoundness` | -100 to 100 | 0 |
| `vignetteFeather` | 0 to 100 | 50 |
| `vignetteHighlights` | 0 to 100 | 0 |
| `calibrationShadowTint` | -100 to 100 | 0 |
| `calibrationRedHue` | -100 to 100 | 0 |
| `calibrationRedSaturation` | -100 to 100 | 0 |
| `calibrationGreenHue` | -100 to 100 | 0 |
| `calibrationGreenSaturation` | -100 to 100 | 0 |
| `calibrationBlueHue` | -100 to 100 | 0 |
| `calibrationBlueSaturation` | -100 to 100 | 0 |

Other parameters: `preset` (name), `profile` (`color`, `monochrome`), `whiteBalance` (`manual`, `auto`), `neutralPoint` (`[x, y]`), `autoTone` (bool), `pointCurve`, `pointCurveRed`, `pointCurveGreen`, `pointCurveBlue`, `pointColors` (list), `upright` (`off`, `auto`, `level`, `vertical`, `full`, `guided`), `guides` (list of lines), `lensProfile` (name), `removeCa` (bool), `fillFrame` (bool), `vignetteStyle` (`highlightPriority`, `colorPriority`, `paintOverlay`), `masks` (list), `seed`.

The curves (`pointCurve` and the curves for red, green and blue) are lists of points `[input, output]` from 0 to 255. `masks` is a list of local adjustments. `preset` selects one of the 49 presets.

## Session state

- `session.v5.photo.lens_profiles`: the lens profiles of the user.
- `session.v5.photo.last_develop`: the settings of the last Camera Raw command.
- `photo::develop::preview(surface, params, options, max_side)`: a fast preview with a smaller image.
- `photo::develop::develop_surface(surface, params, options)`: the full result.
- `photo::develop::apply_json(surface, settings)`: the entry point for a smart filter.
- `photo::develop::params::specs()`: the sliders with their ranges.
- `photo::develop::presets::names()` and `find(name)`: the presets.

## File formats

`file.openRaw` reads DNG and TIFF/EP files with both byte orders.

- Samples: 8, 10, 12, 14 and 16 bits without compression, and lossless JPEG (SOF3) with all seven predictors, in strips or tiles.
- Sensors: Bayer, X-Trans and linear RGB.
- Data: linearization table, black and white levels, active area, default crop, orientation, two color matrices, forward matrices, calibration, `AsShotNeutral`, `AsShotWhiteXY` and baseline exposure.
- Bayer files use a directional method: green follows the edges, and red and blue follow green. The method of Malvar, He and Cutler and a bilinear method are also available. X-Trans files use an interpolation that follows the green channel.

These formats give an error that names the format: Canon CR2 and CR3, Fujifilm RAF, Panasonic RW2, Olympus ORF, Sigma X3F, Minolta MRW, compressed Nikon NEF, compressed Sony ARW and compressed Pentax PEF. DNG files with lossy JPEG, Deflate or floating point numbers also give an error.

## Checks

- The unit tests of this area ran in the merged engine on 21 December 2026. Three tests failed: the radiance of an exposure series, the ghost removal, and the demosaicing of a Bayer pattern. Their causes are corrected. The tests must run again to confirm this.
- A separate small program with the same functions gave these results: The HDR merge of three simulated exposures has an error of 0.006 stops. The ghost removal gives 0.0807 for the true value 0.0804. For the test scene, the directional method has 50.9 to 51.5 dB, the method of Malvar 47.8 to 48.2 dB, and the bilinear method 46.5 to 47.0 dB.
- No raw file of a real camera was available. The tests use a DNG writer that simulates a sensor. This writer uses only predictor 1 of lossless JPEG.
- No check with an independent program ran.

## Performance

No measurement ran in a release build. The test `develop_speed` measures the Camera Raw filter at 1920x1080.

## Limits

- Undo restores the document, but not `bit_depth` and the deep pixels of a changed layer. The session must save them in the undo step.
- `edit.autoAlignLayers` does not accept a layer with a mask.
- X-Trans files do not use the method of Markesteijn.
- A separate command for adaptive wide angle does not exist. A lens profile with a fisheye projection makes a similar correction.
- A panorama has at most 100 million pixels. Larger results become smaller.
- Restart markers in lossless JPEG data must be at the start of a row.
