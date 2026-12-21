# Filters

## Purpose

This area has the core filters of the Filter menu and the runner for all filters. The runner applies a filter to the active layer, a layer mask, a channel or the selection. The filters of the filter gallery (artistic, brush strokes, sketch, texture) are in `filters/gallery/` and use the same registry and the same runner.

| File | Contents |
| --- | --- |
| `filters/registry.rs` | `FilterSpec`, `FilterContext`, `Values`, `Traits`: the description of a filter |
| `filters/runner.rs` | `run`, `preview`, `Job`, `fade`: the steps from a command to the changed layer |
| `filters/mod.rs` | The session state, the list of all filters and the command `filter.last` |
| `filters/core/` | One module for each category, and the shared pixel code |

## Commands

| Command | Parameters | Result |
| --- | --- | --- |
| `filter.last` | none | Use the last filter again with the same values. An error if no filter was used. |

Each filter is a command. All parameters are optional. A value with a wrong type or outside the range gives an error, and the document does not change.

| Command | Parameters: range (default) | Result |
| --- | --- | --- |
| `filter.blur.average` | none | Fill the layer or the selection with its average color. |
| `filter.blur.blur` | none | Make hard edges a little softer. |
| `filter.blur.blurMore` | none | Blur four times as strong as the Blur filter. |
| `filter.blur.boxBlur` | `radius` 1..2000 px (10) | Average the pixels in a square around each pixel. Float version. |
| `filter.blur.gaussianBlur` | `radius` 0..1000 px (6) | Blur with a bell-shaped curve. The radius is the standard deviation. Float version. |
| `filter.blur.motionBlur` | `angle` -360..360° (0); `distance` 1..2000 px (16) | Blur in one direction, like a photo of a moving object. Float version. |
| `filter.blur.radialBlur` | `amount` 1..100 (8); `method` spin, zoom (spin); `quality` draft, good, best (good); `centerX` 0..100 % (50); `centerY` 0..100 % (50) | Blur in circles or along lines from a center point. |
| `filter.blur.shapeBlur` | `radius` 5..1000 px (10); `shape` circle, ring, square, diamond, triangle, pentagon, hexagon, octagon, star, heart, cross, arrow (circle); list `points` | Blur with a shape as the kernel, for example a star or a heart. |
| `filter.blur.smartBlur` | `radius` 0.1..100 px (3); `threshold` 0.1..100 (25); `quality` low, medium, high (low); `mode` normal, edgeOnly, overlayEdge (normal) | Blur the areas between edges, or show the edges. |
| `filter.blur.surfaceBlur` | `radius` 1..100 px (5); `threshold` 2..255 (15) | Blur the grain of surfaces and keep edges. Float version. |
| `filter.blur.lensBlur` | `source` none, transparency, layerMask, alphaChannel (none); `alphaChannel` 0..99 (0); `focalDistance` 0..255 (0); `invert` true, false (false); `shape` triangle, square, pentagon, hexagon, heptagon, octagon (hexagon); `radius` 0..100 px (15); `bladeCurvature` 0..100 (0); `rotation` -360..360° (0); `brightness` 0..100 (0); `threshold` 0..255 (255); `noise` 0..100 % (0); `distribution` uniform, gaussian (uniform); `monochromatic` true, false (false); `seed` 0..999999 (1) | Blur like a camera lens, with the shape of the iris and an optional depth map. |
| `filter.blur.fieldBlur` | `radius` 0..500 px (15); `lightBokeh` 0..100 % (0); `bokehColor` 0..100 % (100); `lightRangeLow` 0..255 (191); `lightRangeHigh` 0..255 (255); `noise` 0..100 % (0); `seed` 0..999999 (1); list `pins` | Blur with a different strength at each pin. |
| `filter.blur.irisBlur` | `radius` 0..500 px (15); `centerX` -100..200 % (50); `centerY` -100..200 % (50); `radiusX` 1..400 % (35); `radiusY` 1..400 % (35); `rotation` -360..360° (0); `roundness` 0..100 % (0); `sharpArea` 0..100 % (50); `lightBokeh` 0..100 % (0); `bokehColor` 0..100 % (100); `lightRangeLow` 0..255 (191); `lightRangeHigh` 0..255 (255); `noise` 0..100 % (0); `seed` 0..999999 (1) | Keep an ellipse sharp and blur the area around it. |
| `filter.blur.tiltShift` | `focus` 0..100 % (55); `band` 0..100 % (24); `transition` 0..100 % (22); `radius` 0..500 px (6); `angle` -360..360° (0); `lightBokeh` 0..100 % (0); `bokehColor` 0..100 % (100); `lightRangeLow` 0..255 (191); `lightRangeHigh` 0..255 (255); `noise` 0..100 % (0); `seed` 0..999999 (1) | Keep a band sharp and blur both sides, like a photo of a small model. |
| `filter.blur.pathBlur` | `speed` 0..500 px (50); `taper` 0..100 % (0); `centered` true, false (true); list `path` | Blur along a path. |
| `filter.blur.spinBlur` | `angle` 0..360° (15); `centerX` -100..200 % (50); `centerY` -100..200 % (50); `radiusX` 1..400 % (35); `radiusY` 1..400 % (35); `rotation` -360..360° (0); `fullArea` 0..100 % (70) | Turn an ellipse around its center, like a wheel. |
| `filter.distort.displace` | `horizontalScale` -999..999 % (10); `verticalScale` -999..999 % (10); `displacementMap` stretchToFit, tile (stretchToFit); `undefinedAreas` wrapAround, repeatEdge (repeatEdge); `mapLayer` 0..2147483647 (0) | Move pixels by the red and green values of another layer. |
| `filter.distort.pinch` | `amount` -100..100 % (60) | Squeeze the image toward the center, or push it out with a negative amount. |
| `filter.distort.polar` | `mode` rectangularToPolar, polarToRectangular (rectangularToPolar) | Bend the image into a circle, or unroll a circle. |
| `filter.distort.ripple` | `amount` -999..999 % (100); `size` small, medium, large (medium) | Move pixels in small waves, like ripples on water. |
| `filter.distort.shear` | `top` -100..100 % (0); `middle` -100..100 % (20); `bottom` -100..100 % (0); `undefinedAreas` wrapAround, repeatEdge (wrapAround); list `curve` | Bend the image along a curve from top to bottom. |
| `filter.distort.spherize` | `amount` -100..100 % (60); `mode` normal, horizontalOnly, verticalOnly (normal) | Wrap the image around a sphere or a cylinder. |
| `filter.distort.twirl` | `angle` -999..999° (120) | Turn the image more in the center than at the edge. |
| `filter.distort.wave` | `generators` 1..999 (1); `wavelengthMin` 1..999 px (64); `wavelengthMax` 1..999 px (64); `amplitudeMin` 0..999 px (12); `amplitudeMax` 0..999 px (12); `scaleX` 0..100 % (100); `scaleY` 0..100 % (100); `type` sine, triangle, square (sine); `undefinedAreas` wrapAround, repeatEdge (repeatEdge); `seed` 0..999999 (1) | Move pixels with one or more wave generators. |
| `filter.distort.zigZag` | `amount` -100..100 % (10); `ridges` 0..20 (5); `style` aroundCenter, outFromCenter, pondRipples (pondRipples) | Make waves in circles around the center, like a stone in a pond. |
| `filter.noise.addNoise` | `amount` 0..400 % (10); `distribution` uniform, gaussian (uniform); `mono` true, false (true); `seed` 0..999999 (1) | Add random values to the pixels, like film grain. Float version. |
| `filter.noise.despeckle` | none | Remove small specks and keep the edges. |
| `filter.noise.dustAndScratches` | `radius` 1..100 px (1); `threshold` 0..255 (0) | Replace pixels that are very different from their neighbors. |
| `filter.noise.median` | `radius` 1..500 px (1) | Replace each pixel with the middle value of the pixels around it. |
| `filter.noise.reduceNoise` | `strength` 0..10 (6); `preserveDetails` 0..100 % (60); `reduceColorNoise` 0..100 % (45); `sharpenDetails` 0..100 % (25); `removeJpeg` true, false (false) | Remove luminance noise, color noise and JPEG blocks and keep the details. |
| `filter.pixelate.colorHalftone` | `radius` 4..127 px (8); `angle1` -360..360° (108); `angle2` -360..360° (162); `angle3` -360..360° (90) | Draw each color channel with dots of different sizes, like a printed page. |
| `filter.pixelate.crystallize` | `cell` 3..300 px (14); `seed` 0..999999 (1) | Collect pixels in polygons with one color. |
| `filter.pixelate.facet` | none | Collect similar pixels in flat areas, like brush strokes. |
| `filter.pixelate.fragment` | none | Average four copies of the image that are 4 pixels away. |
| `filter.pixelate.mezzotint` | `type` fineDots, mediumDots, grainyDots, coarseDots, shortLines, mediumLines, longLines, shortStrokes, mediumStrokes, longStrokes (fineDots); `seed` 0..999999 (1) | Change each channel to a random pattern of full colors. |
| `filter.pixelate.mosaic` | `cell` 1..256 px (12) | Collect pixels in squares with one color. |
| `filter.pixelate.pointillize` | `cell` 3..300 px (5); `seed` 0..999999 (1) | Draw random dots on the background color. |
| `filter.render.clouds` | `scale` 5..1000 % (100); `seed` 0..999999 (99) | Fill the layer with clouds between the foreground and the background color. |
| `filter.render.differenceClouds` | `scale` 5..1000 % (100); `seed` 0..999999 (99) | Mix clouds with the layer by the difference of the colors. |
| `filter.render.fibers` | `variance` 1..64 (16); `strength` 1..64 (4); `seed` 0..999999 (99) | Fill the layer with vertical fibers in the foreground and the background color. |
| `filter.render.lensFlare` | `brightness` 10..300 % (100); `centerX` -100..200 % (35); `centerY` -100..200 % (35); `lens` zoom50to300, prime35, prime105, moviePrime (zoom50to300) | Add the reflections of a bright light in a camera lens. |
| `filter.render.lightingEffects` | `light` point, spot, infinite (spot); `color` color ([255,255,255]); `intensity` -100..100 (35); `hotspot` 0..100 % (45); `centerX` -100..200 % (50); `centerY` -100..200 % (50); `radius` 1..400 % (70); `angle` -360..360° (45); `elevation` 5..90° (55); `exposure` -100..100 (0); `gloss` -100..100 (0); `metallic` -100..100 (0); `ambience` -100..100 (15); `ambientColor` color ([255,255,255]); `texture` none, red, green, blue, luminance, transparency (none); `height` 0..100 (50); `whiteIsHigh` true, false (true); list `lights` | Light the layer with a point, spot or infinite light and an optional relief. |
| `filter.sharpen.sharpen` | none | Increase the contrast between adjacent pixels. |
| `filter.sharpen.sharpenMore` | none | Sharpen with two times the effect of the Sharpen filter. |
| `filter.sharpen.sharpenEdges` | none | Sharpen only the edges and keep smooth areas. |
| `filter.sharpen.smartSharpen` | `amount` 0..500 % (100); `radius` 0.1..64 px (1); `reduceNoise` 0..100 % (10); `remove` gaussian, lens, motion (gaussian); `angle` -360..360° (0); `shadowFade` 0..100 % (0); `shadowWidth` 0..100 % (50); `shadowRadius` 1..100 px (1); `highlightFade` 0..100 % (0); `highlightWidth` 0..100 % (50); `highlightRadius` 1..100 px (1) | Remove Gaussian, lens or motion blur, with less effect in shadows and highlights. |
| `filter.sharpen.unsharpMask` | `amount` 0..500 % (100); `radius` 0.1..1000 px (2); `threshold` 0..255 (0) | Add the difference to a blurred copy where it is larger than the threshold. Float version. |
| `filter.stylize.diffuse` | `mode` normal, darkenOnly, lightenOnly, anisotropic (normal); `seed` 0..999999 (1) | Exchange near pixels at random, like frosted glass. |
| `filter.stylize.emboss` | `angle` -360..360° (135); `height` 1..100 px (3); `amount` 1..500 % (100) | Show the image as a gray relief with light from one side. |
| `filter.stylize.findEdges` | none | Draw the edges of each channel as dark lines on white. |
| `filter.stylize.glowingEdges` | `edgeWidth` 1..14 px (2); `edgeBrightness` 0..20 (6); `smoothness` 1..15 (5) | Draw the edges as bright lines on black. |
| `filter.stylize.halftone` | `cell` 2..128 px (8); `angle` -360..360° (45) | Draw the image with black dots on white. |
| `filter.stylize.oilPaint` | `stylization` 0.1..10 (4); `cleanliness` 0..10 (5); `scale` 0.1..10 (1); `bristleDetail` 0..10 (5); `lighting` true, false (true); `angle` -360..360° (-60); `shine` 0..10 (1.3) | Paint the image with strokes that follow its shapes. |
| `filter.stylize.solarize` | `threshold` 0..255 (128) | Invert the values above a threshold. |
| `filter.stylize.tiles` | `numberOfTiles` 1..99 (10); `maximumOffset` 1..99 % (10); `fillWith` background, foreground, inverse, unaltered (background); `seed` 0..999999 (1) | Cut the image into tiles and move each one a little. |
| `filter.stylize.traceContour` | `level` 0..255 (128); `edge` lower, upper (upper) | Draw thin lines where the channels cross a level. |
| `filter.stylize.wind` | `method` wind, blast, stagger (wind); `direction` fromRight, fromLeft (fromRight); `seed` 0..999999 (1) | Draw thin horizontal lines at the edges, as if wind blows. |
| `filter.other.custom` | `r1c1` to `r5c5` (row, column) -999..999 (`r3c3` 5, its four direct neighbors -1, the others 0); `scale` 1..9999 (1); `offset` -9999..9999 (0); list `kernel` | Calculate each pixel from its neighbors with a table of 5 x 5 weights. |
| `filter.other.highPass` | `radius` 0.1..1000 px (4) | Keep the detail that is smaller than the radius, on gray. Float version. |
| `filter.other.hsbHsl` | `input` rgb, hsb, hsl (rgb); `output` rgb, hsb, hsl (hsb) | Store hue, saturation and brightness or lightness in the three channels, or convert them back. |
| `filter.other.maximum` | `radius` 0.2..500 px (1); `preserve` squareness, roundness (squareness) | Replace each value with the largest value in the area, so that bright areas grow. |
| `filter.other.minimum` | `radius` 0.2..500 px (1); `preserve` squareness, roundness (squareness) | Replace each value with the smallest value in the area, so that dark areas grow. |
| `filter.other.offset` | `horizontal` -30000..30000 px (100); `vertical` -30000..30000 px (100); `undefinedAreas` wrapAround, repeatEdge, transparent (wrapAround) | Move the pixels of the layer. |
| `filter.video.deInterlace` | `eliminate` oddFields, evenFields (oddFields); `createBy` duplication, interpolation (interpolation) | Replace the odd or the even lines of a video picture. |
| `filter.video.ntscColors` | none | Reduce the saturation of colors that a television signal cannot carry. |
| `filter.lens.lensCorrection` | `removeDistortion` -100..100 (0); `fixRedCyan` -100..100 (0); `fixGreenMagenta` -100..100 (0); `fixBlueYellow` -100..100 (0); `vignetteAmount` -100..100 (0); `vignetteMidpoint` 0..100 (50); `verticalPerspective` -100..100 (0); `horizontalPerspective` -100..100 (0); `angle` -360..360° (0); `scale` 50..150 % (100); `edge` transparent, repeatEdge, black (transparent) | Correct distortion, color fringes, dark corners and perspective. |
| `filter.lens.chromaticAberration` | `strength` -100..100 px (5); `centerX` 0..100 % (50); `centerY` 0..100 % (50) | Move the red channel outward and the blue channel inward. |
| `filter.lens.vignette` | `amount` -100..100 (-55); `midpoint` 0..100 (50); `roundness` -100..100 (0); `feather` 0..100 (80) | Make the corners darker or lighter. |
| `filter.distort.lensDistortion` | `amount` -100..100 (30); `zoom` 50..200 % (100); `undefinedAreas` transparent, repeatEdge, black (transparent) | Bend straight lines like a wide-angle lens (barrel) or a long lens (pincushion). |

### Parameters of the runner

Each filter command also accepts these parameters:

| Parameter | Values (default) | Function |
| --- | --- | --- |
| `target` | `auto`, `layer`, `red`, `green`, `blue`, `transparency`, `mask`, `selection`, `alpha:N` or `alpha:name` (`auto`) | The pixels that change. `auto` is the layer. For a layer without pixels, it is the layer mask. |
| `edgeMode` | `auto`, `repeat`, `transparent` (`auto`) | What a blur reads outside the layer: the repeated edge pixel, or transparency. With `auto`, a side of the layer inside the canvas is transparent, and a side at the edge of the canvas repeats its pixels. Filters that do not move pixels across the bounds of the layer always use the repeated edge pixel. |
| `extendBounds` | true, false (true) | A blur can make a layer larger. The limit is 256 pixels outside the canvas. |
| `filterMask` | `none`, `layerMask`, `alpha:N` or `alpha:name` (`none`) | The filter has its full effect where the mask is white. |
| `filterMaskInvert` | true, false (false) | Invert the filter mask. |
| `seed` | whole number | The seed of a filter without a seed parameter. |
| `textureLayer` | layer id | Only for a filter with the texture `Loaded` (Texturizer, Glass, Conté Crayon, Rough Pastels and Underpainting): the layer that gives the texture. |
| `texturePath` | file | Only for the texture `Loaded`: an image file that gives the texture. Use `textureLayer` or `texturePath`, not both. Without them, the texture is the next pixel layer below the active one. The command `filter.filterGallery` has the same two parameters, but it needs one of them. |

The result has the keys `ok`, `filter`, `target`, `layer`, `params`, `area`, `changedPixels` and `precision`. The key `layerBounds` shows the new bounds of a layer that became larger. The key `ignored` has the parameters that the filter does not know.

### Lists

Some filters read a list in addition to the parameters:

| Command | List | Contents |
| --- | --- | --- |
| `filter.blur.shapeBlur` | `points` | The corners of a shape: `[x, y]` from -1 to 1. |
| `filter.blur.fieldBlur` | `pins` | 1 to 64 pins: `{"x": 0..100, "y": 0..100, "blur": 0..500}`. x and y are in percent, blur is in pixels. |
| `filter.blur.pathBlur` | `path` | 2 to 256 points `[x, y]` in percent. |
| `filter.distort.shear` | `curve` | 2 to 100 points `[position, offset]`: position from 0 (top) to 1, offset from -1 to 1. |
| `filter.other.custom` | `kernel` | 25 weights, or 5 rows of 5 weights. |
| `filter.render.lightingEffects` | `lights` | At most 16 more lights, with the light parameters from `light` to `elevation`. |

### Old parameter names

| Command | Old name | New name |
| --- | --- | --- |
| `filter.blur.radialBlur` | `strength` | `amount` |
| `filter.distort.wave` | `wavelength`, `amplitude`, `amp` | the minimum and the maximum of the same name |
| `filter.lens.vignette` | `strength` | `amount`, with the opposite sign |
| `filter.noise.addNoise` | `monochromatic` | `mono` |
| `filter.pixelate.crystallize`, `mosaic`, `pointillize` | `cellSize` | `cell` |
| `filter.stylize.oilPaint` | `radius` | `stylization`, multiplied by 2.5 |

The amount of `filter.noise.addNoise` is now a percentage. Before, it was a number of levels.

## Session state

The state is in `session.v5.filters`.

| Item | Function |
| --- | --- |
| `State::last` | The last filter and its parameters. An undo step does not change it. |
| `State::last_label()` | The name for the menu entry "Last Filter". |
| `State::fade` | The data for the Fade command. It is empty after an undo step and for a new document. |
| `filters::all()`, `filters::find(id)` | The list of filters, and one filter. |
| `FilterSpec::values(&json)` | Checks the parameters and accepts the old names. |
| `filters::preview(session, id, &params, region, scale)` | The result for one part of the canvas. The document does not change. |
| `filters::preview_with(.., &Control)` | The same function with cancel and progress. |
| `filters::quick::Quick` | A copy of the document with the resolution of the screen, for a slider that moves. `picture` gives a part of the document with the command, and with the blend mode, the opacity, the masks and the other layers. |
| `filters::run(session, spec, &params)` | Applies a filter and makes one history step. |
| `Job::prepare(..)`, `into_owned()`, `compute(&Control)`, `Output::commit(..)` | The same work in three steps. The UI can do the step `compute` in another thread. |
| `Control { cancel, progress }` | An `AtomicBool` that stops the filter, and an `AtomicU32` from 0 to 1000. |
| `filters::fade(session, opacity, mode)` | Mixes the result of the last filter with the pixels from before. The opacity is from 0 to 100. |

A smart filter calls `find(id)`, `spec.values(params)` and `spec.run`. Make the context with `..FilterContext::default()`.

## Rules for pixels

- A filter that averages or moves pixels uses premultiplied colors. The hidden color of a transparent pixel has no effect.
- Random patterns depend on the position and on the seed. The number of threads does not change the result.
- Lengths in pixels change with the scale of a preview.
- With a selection, the filters of the Distort category use the bounds of the selection as their area. `filter.distort.displace` and `filter.distort.lensDistortion` use the complete layer.
- Minimum makes the visible area of a layer larger. Maximum makes it smaller.
- A float version operates on the 32-bit data of a layer in a 16-bit or 32-bit document. The other filters use the 8-bit data of the layer.

## File formats

This area has no file formats.

## Checks

The first version of the registry, the runner and the simple blur filters was compiled, and its tests ran: 43 tests passed and 1 test failed. The failed test compares a blur on a smaller image with the full calculation. The code of this function changed, and the test then passed in a separate build with the Sharpen filters (34 tests passed, 1 failed: `smart_sharpen_restores_a_blurred_image`, by a small margin). The code of Smart Sharpen changed after this run.

The tests of these modules did not run: `surface`, `optics`, `distort`, `noise`, `pixelate`, `render`, `stylize`, `other`, `lens`, `morph`. The tests of all filters in `filters/tests.rs` did not run.

There was no comparison with another image program.

## Performance

The speed of the filters is not measured here. The program `rust-engine/examples/bench.rs` measures Gaussian Blur and Unsharp Mask with a document of 3840 x 2160 pixels: `cargo run --release --example bench`. The functions are made for these limits:

- Gaussian Blur, Box Blur, Motion Blur, Median and Surface Blur use a constant time for each pixel at all radii.
- Shape Blur, Lens Blur and the Blur Gallery use a smaller image for large radii.
- The float version of Surface Blur reads at most 441 pixels for each result.

## Limits

- There is no filter for Flame, Tree and Picture Frame.
- Path Blur has one path and one speed. It has no speed for each end point.
- Tilt-Shift has no distortion parameter.
- Lens Correction has no lens profiles.
- Lighting Effects has no presets. The texture is a channel of the same layer.
- The command `filter.blurGallery` still opens the old dialog.
- Fade is possible only until the next change of the pixels.
