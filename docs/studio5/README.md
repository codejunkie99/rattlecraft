# Studio v5 areas

Each area has one page in this folder. A page has the commands with their parameters, the file
formats, the checks of the area, the limits, and the functions for the window. The code of an engine
area is in `rust-engine/src/studio5/`.

Some pages were written before the common build of all areas. For the results of the tests, see the
[test report](../TEST_REPORT.md).

## Document and files

| Page | Subject |
| --- | --- |
| [project](project.md) | Undo, the `.rcraft` project file, recovery files, clipboard and flat export |
| [psd](psd.md) | PSD and PSB files |
| [formats](formats.md) | Preset files of other editors, OpenRaster files, metadata and web export |
| [deep](deep.md) | 16-bit and 32-bit documents, and color modes such as CMYK, Lab and duotone |
| [color](color.md) | ICC profiles, soft proof and gamut warning |
| [print](print.md) | PDF files, print preview, ink plates and print queue |
| [automate](automate.md) | Actions, batch, layer comps, data sets and scripts |

## Layers and pixels

| Page | Subject |
| --- | --- |
| [compositor](compositor.md) | Layer tree, masks, blend modes, layer effects and fill layers |
| [adjust](adjust.md) | Adjustment layers and image adjustments |
| [filters](filters.md) | The Filter menu and the runner for all filters |
| [filter-gallery](filter-gallery.md) | The 66 filters of the filter gallery |
| [smart](smart.md) | Smart objects and smart filters |
| [select](select.md) | Selections, channels, fill and stroke |
| [transform](transform.md) | Free Transform, image size, canvas size, crop and trim |
| [warp](warp.md) | Liquify, puppet warp, perspective warp and warp styles |
| [layout](layout.md) | Artboards, guides, snapping, alignment, notes and measurements |

## Tools and content

| Page | Subject |
| --- | --- |
| [stylus](stylus.md) | Pen input, brush engine and brush library |
| [retouch](retouch.md) | Clone, heal, patch, tone, focus, erase, fill, gradient and paint mix |
| [typography](typography.md) | Type layers, fonts, paragraphs and type on a path |
| [vector](vector.md) | Paths, shapes, Boolean operations, image trace and SVG |
| [photo](photo.md) | Camera Raw, lens correction, raw files, panorama, HDR and focus stack |
| [motion](motion.md) | Frame animation, video timeline and sound |
| [scene3d](scene3d.md) | 3D layers with objects, materials, lights and a camera |
| [shader](shader.md) | Shader language and plug-ins |
| [ai](ai.md) | Selection and removal of objects, and automatic corrections, with classical algorithms |
| [neural](neural.md) | Neural networks on the CPU, and the model for super resolution |

## Programs and checks

| Page | Subject |
| --- | --- |
| [cli](cli.md) | The command-line program `rattlecraft-cli` |
| [mcp](mcp.md) | The MCP server |
| [ui-harness](ui-harness.md) | The test double that compiles and draws the window without Rune |
| [verification](verification.md) | The theorems in `verification/` and their tests |

## The canvas

- The CPU calculates the composite of the layers one time for each change of the document, and also the thumbnails.
- The window gives the composite to Rune as textures of at most 2048 × 2048 pixels. Neighbours share 32 pixels for smooth sampling at the edges.
- Zoom, pan, rotation and mirror only change the place and the matrix of these tiles. No picture is calculated for them.
- After a change, only the changed rectangle of each tile goes to the GPU. The transparency grid is a repeated texture.
- From 200 % the pixels are sharp. Below, sampling is smooth with smaller copies. The CPU finds the selection edge, a shader moves its dashes.
