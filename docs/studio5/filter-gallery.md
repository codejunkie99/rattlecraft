# Filter gallery

## Purpose

The filter gallery has 66 filters: Artistic (15), Brush Strokes (8), Distort (3), Sketch (14),
Texture (6) and Looks (20). `GalleryStack` applies several filters as one step.

The code is in `rust-engine/src/studio5/filters/gallery/`.

| File | Contents |
|---|---|
| `mod.rs` | The list `FILTERS`, the size limit and the rules for all filters |
| `buf.rs` | Float images, Gaussian blur, resampling, color conversion |
| `noise.rs` | Value noise, simplex noise, smooth noise and stroke noise with a seed |
| `flow.rs` | Structure tensor, line integral convolution, difference of Gaussians along the flow, anisotropic Kuwahara filter |
| `brush.rs` | Brush strokes that follow the flow, with a paint height |
| `relief.rs` | Light on a height field, and the textures brick, burlap, canvas and sandstone |
| `cells.rs`, `delaunay.rs` | Voronoi cells, Delaunay triangles |
| `segment.rs`, `raster.rs` | Color clusters, area borders as polygons, area fill with exact anti-aliasing |
| `artistic.rs`, `strokes.rs`, `distort.rs`, `sketch.rs`, `textures.rs`, `looks.rs`, `styles.rs` | The filters |
| `stack.rs` | `GalleryStack` and the command `filter.filterGallery` |

Rules for all filters:

- The alpha does not change. Exceptions: `filter.distort.glass`, `filter.distort.oceanRipple`,
  `filter.plugin.kaleidoscope` and `filter.plugin.tinyPlanet` move the alpha with the colors.
- A pixel with alpha 0 does not add color to the result. A filter first gives it the color of the
  nearest visible pixels. The result keeps the original bytes of this pixel.
- The same image, parameters, colors and seed always give the same result. The number of threads
  has no influence.
- The Sketch filters use the foreground color as ink and the background color as paper.

## Commands

Each filter is one command. The command changes the active layer in one undo step. The caller can
also give `seed` (whole number, default 1). The result is `{"ok": true, "filter": id}`.
All parameters are optional.

The texture option `Loaded` needs a texture image in `FilterContext::map`. Without it, the filter
returns an error. The command `filter.filterGallery` can supply this image.

### `filter.filterGallery`

`gallery::stack::run_command(session, params)` applies a list of filters in one undo step.
This command is not in the catalog yet, because another area owns `filters/mod.rs`.

| Parameter | Value | Default |
|---|---|---|
| `entries` | List of 1 to 32 entries `{"id", "values", "visible"}` | Necessary |
| `seed` | Whole number from 0 to 4294967295 | 1 |
| `textureLayer` | Id of a layer. Its pixels are the texture `Loaded` | None |
| `texturePath` | Path of an image file. Its pixels are the texture `Loaded` | None |

- `id` is the id of any filter in the registry, also of a filter that is not in the gallery.
- `values` has the parameters of the filter. A missing key gives the default value. The key `seed`
  gives this entry its own noise.
- `visible` is true if it is missing. A hidden entry does not run, but its values must be correct.
- The first entry changes the image first.
- The result is `{"ok": true, "applied": [ids], "count", "width", "height"}`.
- An error does not change the document, the history or `dirty`.

Example:

```json
{"entries": [
  {"id": "filter.artistic.paletteKnife", "values": {"strokeSize": 18}},
  {"id": "filter.texture.texturizer", "values": {"texture": "Canvas", "relief": 8}}
]}
```

### Filters

#### Artistic

| Id | Effect | Parameters: range (default) |
|---|---|---|
| `filter.artistic.coloredPencil` | Crosshatched pencil strokes on paper with the background color. Strong detail keeps more strokes. | `pencilWidth` 1 to 24 px (4); `strokePressure` 0 to 15 (8); `paperBrightness` 0 to 50 (25) |
| `filter.artistic.cutout` | Flat pieces of colored paper with simple polygon edges. | `numberOfLevels` 2 to 8 (4); `edgeSimplicity` 0 to 10 (4); `edgeFidelity` 1 to 3 (2) |
| `filter.artistic.dryBrush` | Bristle strokes with little paint along the edges, and fewer tones. | `brushSize` 0 to 10 px (2); `brushDetail` 0 to 10 (8); `texture` 1 to 3 (1) |
| `filter.artistic.filmGrain` | Even grain in the shadows and midtones, and brighter, more saturated highlights. | `grain` 0 to 20 (4); `highlightArea` 0 to 20 (0); `intensity` 0 to 10 (10) |
| `filter.artistic.fresco` | Short round dabs in dark, strong tones with black outlines on plaster. | `brushSize` 0 to 10 px (2); `brushDetail` 0 to 10 (8); `texture` 1 to 3 (1) |
| `filter.artistic.neonGlow` | A glow around the outlines between the foreground and background colors. A negative size makes the glow inside. | `glowSize` -24 to 24 px (5); `glowBrightness` 0 to 50 (15); `glowColor` color (#0000ff) |
| `filter.artistic.paintDaubs` | Daubs of paint with crisp borders and six brush types. | `brushSize` 1 to 50 px (8); `sharpness` 0 to 40 (7); `brushType`: Simple, Light Rough, Dark Rough, Wide Sharp, Wide Blurry, Sparkle (Simple) |
| `filter.artistic.paletteKnife` | Flat strokes of a painting knife. The strokes are smaller where the image has detail. | `strokeSize` 1 to 50 px (25); `strokeDetail` 1 to 3 (3); `softness` 0 to 10 (0) |
| `filter.artistic.plasticWrap` | Shiny plastic film over the shapes of the image. | `highlightStrength` 0 to 20 (15); `detail` 1 to 15 (9); `smoothness` 1 to 15 px (7) |
| `filter.artistic.posterEdges` | Fewer tones and black lines along the edges. | `edgeThickness` 0 to 10 px (2); `edgeIntensity` 0 to 10 (1); `posterization` 0 to 6 (2) |
| `filter.artistic.roughPastels` | Diagonal chalk strokes on a texture. The texture shows more in dark areas. | `strokeLength` 0 to 40 px (6); `strokeDetail` 1 to 20 (4); `texture`: Brick, Burlap, Canvas, Sandstone, Loaded (Canvas); `scaling` 50 to 200 % (100); `relief` 0 to 50 (20); `lightDirection`: Bottom, Bottom Left, Left, Top Left, Top, Top Right, Right, Bottom Right (Bottom); `invert` true or false (false) |
| `filter.artistic.smudgeStick` | Short diagonal smears of the dark areas, and brighter highlights. | `strokeLength` 0 to 10 px (2); `highlightArea` 0 to 20 (0); `intensity` 0 to 10 (10) |
| `filter.artistic.sponge` | Blotches of contrasting tone, as from a wet sponge. | `brushSize` 0 to 10 px (2); `definition` 0 to 25 (12); `smoothness` 1 to 15 (5) |
| `filter.artistic.underpainting` | A soft first painting on a texture, with the final image painted over it. | `brushSize` 0 to 40 px (6); `textureCoverage` 0 to 40 (16); `texture`: Brick, Burlap, Canvas, Sandstone, Loaded (Canvas); `scaling` 50 to 200 % (100); `relief` 0 to 50 (4); `lightDirection`: Bottom, Bottom Left, Left, Top Left, Top, Top Right, Right, Bottom Right (Top); `invert` true or false (false) |
| `filter.artistic.watercolor` | Transparent washes with dark, saturated borders on paper. | `brushDetail` 1 to 14 (9); `shadowIntensity` 0 to 10 (1); `texture` 1 to 3 (1) |

#### Brush Strokes

| Id | Effect | Parameters: range (default) |
|---|---|---|
| `filter.brushStrokes.accentedEdges` | Accents along the edges: white chalk for a high brightness, black ink for a low brightness. | `edgeWidth` 1 to 14 px (2); `edgeBrightness` 0 to 50 (38); `smoothness` 1 to 15 (5) |
| `filter.brushStrokes.angledStrokes` | Diagonal strokes: the light areas and the dark areas go in opposite directions. | `directionBalance` 0 to 100 (50); `strokeLength` 3 to 50 px (15); `sharpness` 0 to 10 (3) |
| `filter.brushStrokes.crosshatch` | Pencil hatching in two directions that keeps the details. | `strokeLength` 3 to 50 px (9); `sharpness` 0 to 20 (6); `strength` 1 to 3 (1) |
| `filter.brushStrokes.darkStrokes` | Short dark strokes in the dark areas and long white strokes in the light areas. | `balance` 0 to 10 (5); `blackIntensity` 0 to 10 (6); `whiteIntensity` 0 to 10 (2) |
| `filter.brushStrokes.inkOutlines` | Fine pen lines over the details. | `strokeLength` 1 to 50 px (4); `darkIntensity` 0 to 50 (20); `lightIntensity` 0 to 50 (10) |
| `filter.brushStrokes.spatter` | Rough borders as from a spatter airbrush. | `sprayRadius` 0 to 25 px (10); `smoothness` 1 to 15 (5) |
| `filter.brushStrokes.sprayedStrokes` | Sprayed strokes of color in one direction. | `strokeLength` 0 to 20 px (12); `sprayRadius` 0 to 25 px (7); `strokeDirection`: Right Diagonal, Horizontal, Left Diagonal, Vertical (Right Diagonal) |
| `filter.brushStrokes.sumiE` | A wet brush with black ink on rice paper: soft, dark borders. | `strokeWidth` 3 to 15 px (10); `strokePressure` 0 to 15 (2); `contrast` 0 to 40 (16) |

#### Distort

| Id | Effect | Parameters: range (default) |
|---|---|---|
| `filter.distort.diffuseGlow` | A glow in the background color over the light areas, with grain that shows the image. | `graininess` 0 to 10 (6); `glowAmount` 0 to 20 (10); `clearAmount` 0 to 20 (15) |
| `filter.distort.glass` | The image behind structured glass. The transparency moves with the image. | `distortion` 0 to 20 (5); `smoothness` 1 to 15 px (3); `texture`: Blocks, Canvas, Frosted, Tiny Lens, Loaded (Frosted); `scaling` 50 to 200 % (100); `invert` true or false (false) |
| `filter.distort.oceanRipple` | The image below moving water. The transparency moves with the image. | `rippleSize` 1 to 15 px (9); `rippleMagnitude` 0 to 20 (9) |

#### Sketch

| Id | Effect | Parameters: range (default) |
|---|---|---|
| `filter.sketch.basRelief` | A low relief with light from one side. Dark areas take the foreground color. | `detail` 1 to 15 (13); `smoothness` 1 to 15 px (3); `lightDirection`: Bottom, Bottom Left, Left, Top Left, Top, Top Right, Right, Bottom Right (Bottom) |
| `filter.sketch.chalkAndCharcoal` | Chalk in the background color and charcoal in the foreground color on gray paper. | `charcoalArea` 0 to 20 (6); `chalkArea` 0 to 20 (6); `strokePressure` 0 to 5 (1) |
| `filter.sketch.charcoal` | Bold charcoal lines at the edges and diagonal strokes in the middle tones. | `charcoalThickness` 1 to 7 px (1); `detail` 0 to 5 (5); `lightDarkBalance` 0 to 100 (50) |
| `filter.sketch.chrome` | Polished metal: the light areas are high and the dark areas are low. | `detail` 0 to 10 (4); `smoothness` 0 to 10 px (7) |
| `filter.sketch.conteCrayon` | Dark crayon and white crayon on textured gray paper. | `foregroundLevel` 1 to 15 (11); `backgroundLevel` 1 to 15 (7); `texture`: Brick, Burlap, Canvas, Sandstone, Loaded (Canvas); `scaling` 50 to 200 % (100); `relief` 0 to 50 (4); `lightDirection`: Bottom, Bottom Left, Left, Top Left, Top, Top Right, Right, Bottom Right (Top); `invert` true or false (false) |
| `filter.sketch.graphicPen` | Fine straight ink strokes in one direction. | `strokeLength` 1 to 15 px (15); `lightDarkBalance` 0 to 100 (50); `strokeDirection`: Right Diagonal, Horizontal, Left Diagonal, Vertical (Right Diagonal) |
| `filter.sketch.halftonePattern` | A halftone screen that keeps all tones. | `size` 1 to 12 px (1); `contrast` 0 to 50 (5); `patternType`: Circle, Dot, Line (Dot) |
| `filter.sketch.notePaper` | Two sheets of handmade paper. The dark areas are holes in the top sheet. | `imageBalance` 0 to 50 (25); `graininess` 0 to 20 (10); `relief` 0 to 25 (11) |
| `filter.sketch.photocopy` | Toner stays at the edges of the dark areas, as in an old photocopy. | `detail` 1 to 24 px (7); `darkness` 1 to 50 (8) |
| `filter.sketch.plaster` | Wet plaster: the dark areas are raised and the light areas are low. | `imageBalance` 0 to 50 (20); `smoothness` 1 to 15 px (2); `lightDirection`: Bottom, Bottom Left, Left, Top Left, Top, Top Right, Right, Bottom Right (Top) |
| `filter.sketch.reticulation` | Film emulsion that shrinks into clumps in the shadows and fine grain in the highlights. | `density` 0 to 50 (12); `foregroundLevel` 0 to 50 (40); `backgroundLevel` 0 to 50 (5) |
| `filter.sketch.stamp` | The print of a rubber stamp in two colors. | `lightDarkBalance` 0 to 50 (25); `smoothness` 1 to 50 px (5) |
| `filter.sketch.tornEdges` | Torn paper in two colors with rough borders. | `imageBalance` 0 to 50 (25); `smoothness` 1 to 15 (11); `contrast` 1 to 25 (17) |
| `filter.sketch.waterPaper` | Paint that flows along the fibers of wet paper. | `fiberLength` 3 to 50 px (15); `brightness` 0 to 100 (60); `contrast` 0 to 100 (80) |

#### Texture

| Id | Effect | Parameters: range (default) |
|---|---|---|
| `filter.texture.craquelure` | Fine cracks in a layer of plaster. The cracks bend along the contours of the image. | `crackSpacing` 2 to 100 px (15); `crackDepth` 0 to 10 (6); `crackBrightness` 0 to 10 (9) |
| `filter.texture.grain` | Ten types of grain. Sprinkles use the background color, and Stippled uses the foreground color. | `intensity` 0 to 100 (40); `contrast` 0 to 100 (50); `grainType`: Regular, Soft, Sprinkles, Clumped, Contrasty, Enlarged, Stippled, Horizontal, Vertical, Speckle (Regular) |
| `filter.texture.mosaicTiles` | Small irregular tiles with grout between them. | `tileSize` 2 to 100 px (12); `groutWidth` 1 to 15 px (3); `lightenGrout` 0 to 10 (9) |
| `filter.texture.patchwork` | Squares with the mean color of their area. The squares have different heights. | `squareSize` 0 to 10 px (4); `relief` 0 to 25 (8) |
| `filter.texture.stainedGlass` | Glass cells of one color with borders in the foreground color. Light comes from the center. | `cellSize` 2 to 50 px (10); `borderThickness` 1 to 20 px (4); `lightIntensity` 0 to 10 (3) |
| `filter.texture.texturizer` | Brick, burlap, canvas, sandstone or a loaded texture on the surface of the image. | `texture`: Brick, Burlap, Canvas, Sandstone, Loaded (Canvas); `scaling` 50 to 200 % (100); `relief` 0 to 50 (4); `lightDirection`: Bottom, Bottom Left, Left, Top Left, Top, Top Right, Right, Bottom Right (Top); `invert` true or false (false) |

#### Looks

| Id | Effect | Parameters: range (default) |
|---|---|---|
| `filter.plugin.ortonGlow` | A soft bright copy of the image over the sharp image. | `radius` 1 to 200 px (4); `amount` 0 to 100 % (45); `saturation` -100 to 100 % (0); `contrast` 0 to 100 % (0) |
| `filter.plugin.filmGrain` | Grain of a film. The grain follows the tone: it is strongest in the midtones. | `amount` 0 to 100 % (18); `size` 0.5 to 8.0 px (1.0); `roughness` 0 to 100 % (40); `shadows` 0 to 100 % (60); `highlights` 0 to 100 % (40); `monochromatic` true or false (true) |
| `filter.plugin.tealOrange` | Teal shadows and orange highlights at the same brightness. | `amount` 0 to 100 % (65); `balance` -100 to 100 % (0); `protectSkin` 0 to 100 % (50); `contrast` 0 to 100 % (15) |
| `filter.plugin.duotone` | Two colors: one for the shadows and one for the highlights. | `shadowColor` color (#103458); `highlightColor` color (#fac85c); `balance` -100 to 100 % (0); `contrast` 0 to 100 % (0); `amount` 0 to 100 % (100) |
| `filter.plugin.edgeSketch` | Pencil lines along the edges on paper, with optional hatching and color. | `lineWidth` 1 to 12 px (1); `sensitivity` 0 to 100 % (50); `hatching` 0 to 100 % (0); `colorAmount` 0 to 100 % (0); `lineColor` color (#000000); `paperColor` color (#ffffff) |
| `filter.plugin.halation` | Red light around the highlights, as on film without a full light barrier. The work happens in linear light. | `threshold` 0 to 100 % (75); `radius` 1 to 200 px (24); `amount` 0 to 100 % (60); `tint` color (#ff4818) |
| `filter.plugin.bleachBypass` | The silver stays in the film: more contrast and less color. | `amount` 0 to 100 % (70); `contrast` 0 to 100 % (25); `grain` 0 to 100 % (15) |
| `filter.plugin.crossProcess` | Film in the wrong chemistry: each color layer gets its own curve. | `process`: Slide Film in Negative Chemistry, Negative Film in Slide Chemistry (Slide Film in Negative Chemistry); `amount` 0 to 100 % (80); `saturation` -100 to 100 % (15) |
| `filter.plugin.infrared` | Infrared film: plants get bright and a blue sky gets dark. | `style`: Black & White, Aerochrome, Blue Sky (Black & White); `foliage` 0 to 100 % (80); `glow` 0 to 100 % (35); `glowRadius` 1 to 200 px (12); `grain` 0 to 100 % (15) |
| `filter.plugin.risograph` | Two to four spot inks with a screen. The plates do not align exactly. | `inks` 2 to 4 (3); `ink1` color (#0078bf); `ink2` color (#ff48b0); `ink3` color (#ffe800); `ink4` color (#464648); `paper` color (#f6f2e8); `screen`: Grain, Line, Dot (Grain); `screenSize` 2 to 24 px (3); `misregistration` 0 to 20 px (2) |
| `filter.plugin.cyanotype` | Prussian blue print on watercolor paper. | `exposure` -100 to 100 % (0); `contrast` 0 to 100 % (35); `paperTexture` 0 to 100 % (30); `brushedEdge` 0 to 100 % (0); `blue` color (#082c5c); `paper` color (#f4f0e2) |
| `filter.plugin.vintagePrint` | An old color print: faded dyes, yellow paper, dark corners, dust and a white border. | `fade` 0 to 100 % (50); `warmth` 0 to 100 % (50); `vignette` 0 to 100 % (35); `grain` 0 to 100 % (25); `dust` 0 to 100 % (20); `border` 0 to 200 px (16) |
| `filter.plugin.glitch` | Errors of a digital video: shifted blocks, separate color channels, wrong macro blocks and sorted pixels. | `amount` 0 to 100 % (50); `blockHeight` 2 to 200 px (28); `channelShift` 0 to 100 px (8); `corruption` 0 to 100 % (25); `pixelSort` 0 to 100 % (0); `scanlines` 0 to 100 % (20) |
| `filter.plugin.crt` | A picture tube: color mask, scanlines, curved glass, glow and dark corners. | `mask`: Aperture Grille, Shadow Mask, Slot Mask, None (Aperture Grille); `maskSize` 2 to 24 px (3); `maskStrength` 0 to 100 % (45); `scanlines` 0 to 100 % (45); `lineHeight` 2 to 24 px (4); `curvature` 0 to 100 % (25); `bloom` 0 to 100 % (40); `convergence` 0 to 10 px (1); `vignette` 0 to 100 % (35) |
| `filter.plugin.pixelArt` | Large pixels in the colors of a palette, with optional dither. | `cellSize` 1 to 64 px (6); `palette`: Adaptive, PICO-8, Game Boy, Commodore 64, CGA, ZX Spectrum, Grayscale (Adaptive); `colors` 2 to 64 (16); `dither`: None, Bayer 2x2, Bayer 4x4, Bayer 8x8, Floyd-Steinberg, Atkinson (Bayer 4x4); `ditherStrength` 0 to 100 % (60) |
| `filter.plugin.lowPoly` | Triangles with one color. The corners lie on the edges of the image. | `cellSize` 6 to 200 px (32); `edgeSnap` 0 to 100 % (85); `facets` 0 to 100 % (20); `outline` 0 to 100 % (0) |
| `filter.plugin.asciiArt` | Characters whose shape and weight are closest to each part of the image. | `characterWidth` 4 to 64 px (9); `characters`: Full ASCII, Simple, Letters, Binary (Full ASCII); `colors`: Image, Foreground and Background, Green Screen (Image); `contrast` 0 to 100 % (40); `invert` true or false (false) |
| `filter.plugin.isometricTiles` | Blocks in isometric view. Bright parts of the image give high blocks. | `tileSize` 6 to 200 px (28); `height` 0 to 200 % (80); `contrast` 0 to 100 % (60) |
| `filter.plugin.kaleidoscope` | Mirrored segments around the center. The alpha moves with the image. | `segments` 2 to 32 (6); `rotation` -180 to 180° (0); `centerX` 0 to 100 % (50); `centerY` 0 to 100 % (50); `zoom` 25 to 400 % (100) |
| `filter.plugin.tinyPlanet` | Stereographic projection of a panorama: the lower edge becomes the ground of a planet. The alpha moves with the image. | `zoom` 10 to 400 % (100); `rotation` -180 to 180° (0); `insideOut` true or false (false); `seamBlend` 0 to 50 % (12) |

## Session state

The gallery keeps no state in the session. The UI holds the `GalleryStack` while the dialog is open.

Public items for the UI, in `studio5::filters::gallery`:

| Item | Use |
|---|---|
| `FILTERS: &[FilterSpec]` | All 66 filters in menu order. `category` gives the group, `params` gives the dialog |
| `MAX_PIXELS` | The largest image that a filter accepts |
| `stack::StackEntry { id, values, visible }` | One effect layer. `new(id)` and `with(key, value)` make an entry |
| `stack::GalleryStack { entries }` | The list of effect layers |
| `GalleryStack::from_json(&Value)`, `to_json()` | Read and write `{"entries": [...]}`. `from_json` also checks all values |
| `GalleryStack::check()` | Checks the ids and values without a change to an image |
| `GalleryStack::render(&Surface, &FilterContext)` | Returns the result of all visible entries |
| `GalleryStack::render_scaled(&Surface, &FilterContext, scale)` | The same for a preview image that is `scale` times the original size |
| `stack::MAX_ENTRIES` | The largest number of entries (32) |
| `stack::COMMAND`, `stack::run_command(session, params)` | The command `filter.filterGallery` |

## File formats

The gallery writes no files. A stack has this JSON form:

```json
{"entries": [{"id": "filter.sketch.stamp", "values": {"smoothness": 5, "seed": 7}, "visible": true}]}
```

An unknown field, an unknown filter id, an unknown parameter or a value outside its range gives an
error that names the problem.

## Decisions

- Parameter names, ranges and defaults follow the Filter Gallery of Photoshop. The algorithms are
  our own, so the pixels are not equal to the pixels of Photoshop.
- The commands `filter.plugin.ortonGlow`, `filmGrain`, `tealOrange`, `duotone` and `edgeSketch` had no
  parameters before. A call without parameters still works. The defaults use the old strengths
  (radius 4 and 45 %, 18 %, 65 %, and the two old duotone colors), but the pixels are different.
- A normal photo has no infrared data. `filter.plugin.infrared` finds plants and sky by their color.
- `filter.plugin.risograph` finds the amount of each ink with a least squares fit in the density of the
  inks. Each amount stays between 0 and 1.
- The NES palette is not in `filter.plugin.pixelArt`, because its exact colors were not available.

## Checks

State of this page: the last changes and the new tests are **not compiled yet**. The common build of
all areas does this. The lists below say what ran and what did not.

What ran:

- The 28 tests of the module `studio5::filters` passed. 27 of them test the shared modules of the gallery. This
  was before the Texture and Looks filters existed.
- An optimized scratch build of all 66 filters had no errors.
- Contact sheets of all 66 filters on a rendered still life (960x540) and on `examples/sierra_dusk.png` were viewed.
  The code of ten weak filters was then corrected.
- Comparison with independent programs, on the same scratch build:

| Check | Result |
|---|---|
| `ortonGlow`, radius 4, against a Gaussian convolution in NumPy | Mean error 0.25 levels, largest error 0.6 levels |
| `ortonGlow`, radius 13, against NumPy | Mean error 0.26 levels, largest error 2.5 levels |
| `ortonGlow`, radius 4, amount 100, against ImageMagick (`-blur`, `-compose screen`) | Mean error 0.50 levels, largest error 1.0 level |
| `duotone` against NumPy | Mean error 0.25 levels, largest error 0.5 levels |
| `pixelArt` with the palette PICO-8, colors counted by Pillow | 15 colors, and each cell has one color |
| `kaleidoscope` with 6 segments, compared with itself after a rotation of 60 degrees in NumPy | Mean error 0.93 levels |

What did not run:

- The tests in `tests.rs` (21), `stack.rs` (9) and `looks.rs` (2). They cover all sizes and parameter ends,
  1, 2 and 3 threads, transparent pixels, the effect of each parameter, known answers and the command.
- The complete engine test suite with these files.
- The final constants of the filters with a star in the table below. The constants of Plastic Wrap and Sponge come
  from a prototype in NumPy. The new forms of Cutout, Paint Daubs, Poster Edges, Rough Pastels, Underpainting,
  Risograph, Halation and ASCII Art were not viewed.
- Contact sheets after the corrections.

## Performance

Image: 1920x1080. Default parameters, optimized build, best of 3 runs. The machine has 4 cores, but other programs used
it at the same time (load average 10). The filters got about one core, so the wall time is almost the processor time
of all threads. A star marks a filter that changed after the measurement.

| Filter | Wall ms | CPU ms | Filter | Wall ms | CPU ms |
|---|---|---|---|---|---|
| `artistic.coloredPencil` | 328 | 410 | `artistic.cutout` * | 170 | 293 |
| `artistic.dryBrush` | 1043 | 1870 | `artistic.filmGrain` | 53 | 90 |
| `artistic.fresco` | 970 | 2563 | `artistic.neonGlow` | 128 | 193 |
| `artistic.paintDaubs` * | 677 | 790 | `artistic.paletteKnife` | 894 | 1110 |
| `artistic.plasticWrap` * | 179 | 213 | `artistic.posterEdges` * | 1017 | 1337 |
| `artistic.roughPastels` * | 515 | 543 | `artistic.smudgeStick` | 277 | 337 |
| `artistic.sponge` * | 634 | 770 | `artistic.underpainting` * | 1325 | 1577 |
| `artistic.watercolor` | 984 | 1053 | `brushStrokes.accentedEdges` | 819 | 1113 |
| `brushStrokes.angledStrokes` | 526 | 667 | `brushStrokes.crosshatch` | 711 | 637 |
| `brushStrokes.darkStrokes` | 469 | 437 | `brushStrokes.inkOutlines` | 1047 | 1017 |
| `brushStrokes.spatter` | 168 | 167 | `brushStrokes.sprayedStrokes` | 314 | 297 |
| `brushStrokes.sumiE` | 1817 | 1787 | `distort.diffuseGlow` | 137 | 120 |
| `distort.glass` | 248 | 357 | `distort.oceanRipple` | 196 | 267 |
| `sketch.basRelief` | 92 | 100 | `sketch.chalkAndCharcoal` | 204 | 223 |
| `sketch.charcoal` | 888 | 1130 | `sketch.chrome` | 240 | 200 |
| `sketch.conteCrayon` | 389 | 477 | `sketch.graphicPen` | 131 | 137 |
| `sketch.halftonePattern` | 94 | 103 | `sketch.notePaper` | 230 | 190 |
| `sketch.photocopy` | 136 | 133 | `sketch.plaster` | 176 | 187 |
| `sketch.reticulation` | 168 | 187 | `sketch.stamp` | 88 | 103 |
| `sketch.tornEdges` | 130 | 123 | `sketch.waterPaper` | 678 | 707 |
| `texture.craquelure` | 1080 | 813 | `texture.grain` | 160 | 83 |
| `texture.mosaicTiles` | 555 | 350 | `texture.patchwork` | 214 | 100 |
| `texture.stainedGlass` | 660 | 453 | `texture.texturizer` | 584 | 413 |
| `plugin.ortonGlow` | 403 | 277 | `plugin.filmGrain` | 238 | 150 |
| `plugin.tealOrange` | 103 | 80 | `plugin.duotone` | 66 | 60 |
| `plugin.edgeSketch` | 1392 | 1047 | `plugin.halation` * | 388 | 310 |
| `plugin.bleachBypass` | 262 | 197 | `plugin.crossProcess` | 76 | 77 |
| `plugin.infrared` | 253 | 260 | `plugin.risograph` * | 1382 | 1377 |
| `plugin.cyanotype` | 476 | 483 | `plugin.vintagePrint` | 417 | 357 |
| `plugin.glitch` | 135 | 140 | `plugin.crt` | 465 | 437 |
| `plugin.pixelArt` | 88 | 77 | `plugin.lowPoly` | 536 | 507 |
| `plugin.asciiArt` * | 124 | 130 | `plugin.isometricTiles` * | 1128 | 1560 |
| `plugin.kaleidoscope` | 688 | 697 | `plugin.tinyPlanet` * | 976 | 1287 |

The target is 300 ms. Under this load, 35 of 66 filters needed more. A measurement on a free machine did not run.
These filters need the most processor time (more than 1200 ms) and are the first candidates for an improvement:
`artistic.dryBrush`, `artistic.fresco`, `artistic.posterEdges`, `artistic.underpainting`, `brushStrokes.sumiE`, `plugin.risograph`, `plugin.isometricTiles`, `plugin.tinyPlanet`.

## Limits

- An image can have at most 64 megapixels (67,108,864 pixels). A larger image gives an error.
- `filter.filterGallery` is not in the catalog until the owner of `filters/mod.rs` adds it.
- The single commands cannot use the texture `Loaded`, because `filters::run` gives no texture image.
- The patterns of brick, burlap, canvas, sandstone and the noise have a size in pixels of the image. A preview with a
  smaller scale shows these patterns too large, because a filter does not get the preview scale.
- The filters work on RGBA with 8 bits for each channel. The calculation uses 32-bit float values.
- `filter.plugin.lowPoly` makes the cells larger than requested if the image needs more than 400,000 cells.
