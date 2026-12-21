# Color management

## Purpose

This area reads, writes and uses ICC profiles. A document can have an RGB or gray profile and a press (CMYK) profile. The commands assign a profile, convert a document to a profile, show a soft proof and show colors that the press cannot print. The code is in `rust-engine/src/studio5/color/`.

A document without a profile uses sRGB. A document without a press profile uses the working CMYK space of the color settings. The first value of that setting is "RattleCraft Coated 300 %".

## Commands

"Built-in profile" is one of: `sRGB`, `Display P3`, `Adobe RGB compatible`, `ProPhoto compatible`, `Rec. 709`, `Rec. 2020`, `Linear sRGB`, `Gray Gamma 2.2`, `Gray Dot Gain 20%`. The value `File` uses the ICC file in `path`. "Intent" is one of: `perceptual`, `relativeColorimetric` (default), `saturation`, `absoluteColorimetric`.

| Id | Parameters (range, default) | Result |
| --- | --- | --- |
| `edit.assignProfile` | `profile` (built-in profile, `Working RGB`, `Working Gray`, `None`, `File`; `sRGB`), `path` | The document gets the profile. The pixel values do not change. One undo step. |
| `edit.convertToProfile` | `profile` (as above without `None`, and `RattleCraft Coated 300%`, `Press`; `sRGB`), `path`, `intent`, `blackPointCompensation` (true), `dither` (true), `flatten` (false) | All colors of the document change to the profile and the appearance stays. One undo step. |
| `edit.colorSettings` | `workingRgb`, `workingRgbPath`, `workingGray`, `workingGrayPath`, `workingCmyk`, `workingCmykPath`, `rgbPolicy`, `grayPolicy`, `cmykPolicy` (`preserve`, `convertToWorking`, `off`; `preserve`), `intent`, `blackPointCompensation`, `dither` | The settings of the application change. A parameter that is not there keeps its value. |
| `edit.customCmyk` | `name` (`Custom CMYK`), `inkLimit` (150 to 400; 300), `blackLimit` (0 to 100; 100), `blackGeneration` (`None`, `Light`, `Medium`, `Heavy`, `Maximum`; `Medium`), `dotGain` (0 to 24; 13), `blackDotGain` (0 to 24; 16), `use` (`document`, `working`, `none`; `document`), `path` | A new CMYK profile from the ink model. `path` saves it. |
| `edit.loadProfile` | `path` (necessary), `use` (`auto`, `document`, `press`, `proof`, `workingRgb`, `workingGray`, `workingCmyk`; `auto`) | The profile of the file is in use. |
| `edit.saveProfile` | `profile` (`Document`), `version` (`original`, `2`, `4`; `original`), `path` (default: a name in the output directory) | An ICC file. Only built-in RGB, gray and Lab profiles can change the version. |
| `edit.profileInfo` | `profile` (`Document`), `path` | Header, tags, primaries, white and black of a profile. |
| `edit.listProfiles` | none | All built-in profiles and the profiles in use. |
| `view.proofSetup` | `profile` (built-in profile, `Press`, `RattleCraft Coated 300%`, `File`; `Press`), `path`, `intent`, `blackPointCompensation` (true), `simulatePaper` (false), `simulateBlackInk` (false), `preserveNumbers` (false) | The soft proof has new conditions. |
| `view.proofColors` | `enabled` (without it, the command changes the state) | Soft proof on or off. |
| `view.gamutWarning` | `enabled` (without it, the command changes the state), `color` (`[148, 163, 184]`), `opacity` (0 to 100; 100), `threshold` (0.1 to 50 ΔE2000; 2) | Gamut warning on or off. |
| `view.gamutData` | `profile` (`Press`), `path`, `steps` (2 to 32; 12) | Lab vertices, colors, triangles and volume of the gamut. |
| `image.colorValues` | `color` | The color in all color models, and the nearest named color. |
| `image.convertColors` | `colors` (necessary; RGB and gray 0 to 255, CMYK 0 to 100, Lab in its usual units), `from`, `fromPath` (`Document`), `to`, `toPath` (`Press`), `intent`, `blackPointCompensation` | The converted color values. |
| `image.colorHarmony` | `color`, `rule` (`complementary`, `splitComplementary`, `analogous`, `triadic`, `square`, `tetradic`, `monochromatic`, `shades`), `angle` (1 to 90; 30), `perceptual` (true) | The colors of the harmony. |
| `image.contrastCheck` | `color`, `background`, `target` (1 to 21; 4.5) | WCAG contrast ratio, the levels, and a color that has the target contrast. |
| `image.colorDifference` | `color`, `reference` | ΔE 76, ΔE 94 and ΔE2000. |
| `image.colorTemperature` | `kelvin` (1000 to 25000; 6500) | The RGB color of a black body. |

`file.save` and `file.export.*` read one more parameter, `embedProfile`. If it is not there, a document that has a profile embeds it. `true` always embeds a profile. `false` never does.

## Session state

The state is `session.v5.color`:

- `document_profile`: the profile of the document, or `None`.
- `press_profile`: the CMYK profile of the document, or `None`.
- `settings`: working spaces, policies, intent, black point compensation and dither.
- `proof`: the conditions of the soft proof and of the gamut warning.

`document_profile` and `press_profile` are part of the document. A project file keeps them. `settings` and `proof` are part of the application.

`session.gamut_warning` is the only switch of the gamut warning. If the user interface changes `session.proof_profile`, the new value has priority over the last Proof Setup.

Functions for the user interface and for other areas:

- `color::to_press_cmyk`, `to_press_cmyk_with`, `from_press_cmyk`, `to_srgb`, `tag_new_document`, `apply_view`
- `color::profiles::{document, press, working, by_name, from_file, summary, details, between, transform}`
- `color::view::current`: the display conditions that are in use
- `color::display::Monitor`: `new` reads the ICC data of a monitor, and `apply` changes sRGB pixels to its colors
- `color::manage::{ColorMap, assign, convert, Options}`: `ColorMap` converts single colors, surfaces, 32-bit buffers and layer styles
- `color::embed::{read, write}`, `color::gamut::mesh`, `color::names::nearest`
- `color::spaces`: ΔE, Lab, LCH, Oklab, Oklch, HSL, HSV, CMYK, harmony, contrast and Kelvin

## Monitor profile

The engine gives sRGB pixels to the window, also with a soft proof. The window changes the tiles of the stage to the profile of the monitor as the last step. The code is in `rune-app/src/display.rs`. The navigator, the thumbnails, the eyedropper, the histogram and the export stay sRGB.

The setting is in Preferences, Interface, "Monitor profile":

| Value | Result |
| --- | --- |
| Automatic (default) | Linux: the profile from `colormgr`, or else the property `_ICC_PROFILE` from `xprop`. Both programs together have one second. If they do not exist, the stage shows sRGB. macOS: no change, because Rune marks the window as sRGB (`MacColorSpace::Srgb` is its default), and macOS changes the colors. Windows: the stage shows sRGB. |
| sRGB | The pixels do not change. |
| ICC file | An RGB profile from a file. A file that does not work leaves the old setting. |

The transform is relative colorimetric with black point compensation. A cache keeps it by the hash of the profile. A profile with curves and a matrix has an exact 8-bit calculation, because a table with 33 points has errors of more than one step in dark colors. A profile with tables uses a table with 49 points for each channel and tetrahedral interpolation.

## File formats

The parser reads ICC versions 2 and 4. It reads the device classes monitor, input, output, color space and abstract, and the types `XYZ `, `curv`, `para`, `mft1`, `mft2`, `mAB `, `mBA `, `text`, `desc`, `mluc`, `sf32`, `chrm` and `cicp`. All sizes have limits.

| Format | Open | Save |
| --- | --- | --- |
| PNG | `cICP`, `iCCP`, `sRGB`, `gAMA`, `cHRM` | `iCCP` |
| JPEG | `APP2` in many segments | `APP2` in many segments |
| TIFF | tag 34675 | tag 34675 |
| WebP | `ICCP` | `ICCP` |
| PSD | resource 1039 | The PSD area writes it. |

These steps do not change pixels. A profile that is already in an encoded file stays there. PNG is the exception. An embedded CMYK profile becomes the press profile, because the pixels are RGB after decoding.

## Decisions

- Pixel storage stays RGB after a conversion to CMYK. The conversion limits the pixels to colors that the press can print, sets the press profile and sets the color mode.
- 32-bit documents use linear values. They can convert only to profiles with primaries.
- The soft proof and the gamut warning limit the colors to the values that the proof device can hold. This is true for RGB devices too.
- The dither does not change areas of one color, and it does not change indexed documents.
- The CMYK profile is a calculation. It uses a Neugebauer model with a Yule-Nielsen factor of 2, dot gain of 13 % (C, M, Y) and 16 % (K), and a total ink limit of 300 %. The solid ink colors are aim values for coated paper of ISO 12647-2 that the author wrote from memory. No person compared them with the standard. Do not use the profile as a replacement for a measured profile.
- Some profiles have no table for the selected intent. LittleCMS then uses 0 as the black point. This engine measures the black point of the table that it uses. The results are different for such CMYK profiles.

## Checks

The complete test run of the merged engine includes all tests of this area. The result is in the
[test report](../TEST_REPORT.md).

These checks compare the area with other programs:

- ΔE2000: the function gives the published values of all 34 pairs of Sharma, Wu and Dalal with an error below 0.0001.
- LittleCMS 2.19 compared with `image.convertColors`: 9 source profiles that were on the computer, 8 destinations, 4 intents, black point compensation on and off. 448 conversions, 0 errors. The numbers are differences in steps of 1/255:

| Intent | Maximum | Mean |
| --- | --- | --- |
| Perceptual | 0.124 | 0.0006 |
| Saturation | 0.124 | 0.0006 |
| Absolute colorimetric | 0.326 | 0.0009 |
| Relative colorimetric, without the CMYK source with black point compensation | 0.33 | not calculated separately |
| Relative colorimetric, CMYK source with black point compensation | 19.4 | 3.3 |

The last row is the black point difference in "Decisions".

- "RattleCraft Coated 300 %": 625 ink mixes went from ink to Lab, to ink and to Lab. ΔE2000 was 0.108 on average and 1.378 at most. sRGB black gives 299.2 % ink. A gray ramp stays neutral (chroma below 0.6) down to L* 10. The press cannot print L* 5: the table gives a color with L* 10.8 and chroma 2.1 for it. This check used only this engine.
- 139 named colors have the same values as Pillow `ImageColor`.

The first complete run of the engine tests found one defect and one wrong test in this area. The gamut warning did not mark colors for an RGB proof device. A test expected no pixels from a function that makes one pixel at least. Both are corrected.

## Performance

The CMYK profile calculation took approximately 2.4 s in a debug build on a computer with much other work. The program does it one time and keeps the result. There is no measurement of a release build. The target of 20 ms for an RGB conversion of 1920x1080 pixels is not verified.

## Limits

- The stage uses one monitor profile. A second monitor with another profile shows wrong colors.
- Windows: the program does not read the profile of the system. Select the ICC file in Preferences.
- The start of the program on Linux can wait one second if `colormgr` or `xprop` does not answer. The text format of these programs is from memory. The tests use an example text, and no test ran with the real programs.
- The monitor step changes a complete tile after each change of the picture. There is no measurement of its time.
- A monitor profile with tables can be wrong by 4 steps in the codes 1 to 4. This is a calculation for the gray axis and a curve of 2.2. Profiles with curves and a matrix do not have this error.
- Rounding to 8 bits loses accuracy in colors that have one dark channel. For sRGB to Adobe RGB and back, 7.6 % of 5832 test colors changed by more than one step. The largest change was 9 steps. Use 16 or 32 bits for more than one conversion.
- GIF files and BMP version 5 files do not keep a profile.
- No other program opened the built-in profiles or the files with embedded profiles yet.
- A 32-bit document that has a profile with a different curve from sRGB embeds the profile without a change, but the 8-bit export uses the sRGB curve.
- Device link and abstract profiles work only through `transform::link`. There is no command.
- Colors in the states of other areas (for example vector and typography) convert only if `ColorMap::document` knows them.
