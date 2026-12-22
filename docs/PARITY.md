# Comparison with PhotoCraft

This page compares the functions of RattleCraft with the public statements about PhotoCraft.

- The source for PhotoCraft is its public page: <https://getartcraft.com/apps/photocraft>
  (version 0.24.6, "early alpha"). Nobody ran PhotoCraft or read its source code for this page.
- The source for RattleCraft is the source code of this repository.
- "Complete" means: the code for the public statement exists, and we know no gap. It does not mean
  that the results are equal to the results of PhotoCraft or Photoshop.
- This page has no test results. See the test report [`TEST_REPORT.md`](TEST_REPORT.md).

The column "State" has one of these values: complete, partial with the exact gap, or missing.

## Numbers

A script counted the entries in the source code.

| Item | Number | Source |
|---|---|---|
| Commands | 1007 (240 base commands and 767 commands of the areas) | `studio5::project::catalog::command_catalog` |
| Areas | 25 | `rust-engine/src/studio5/` |
| Filters | 135 (69 core filters and 66 filters of the gallery) | `studio5/filters/core/`, `studio5/filters/gallery/` |
| Types of adjustment layers | 16 | `studio5/adjust/model.rs` |
| Kinds of layer effects | 10 | `studio5/compositor/style.rs` |
| Tools of the window | 54 in 21 groups | `rune-app/src/tools/catalog.rs` |
| Panels of the window | 18 | `rune-app/src/panels/mod.rs` |
| Tools of the MCP server | 15, and 7 more for an open window | `rust-engine/src/mcp/tools.rs`, `rust-engine/src/mcp/window.rs` |
| Theorems | 244 | `tools/check_proofs.py` |

The 10 kinds of layer effects are drop shadow, inner shadow, outer glow, inner glow, bevel and
emboss, satin, color overlay, gradient overlay, pattern overlay and stroke.

## Functions that PhotoCraft states

In these tables, each statement in the column "PhotoCraft" comes from the
[public page](https://getartcraft.com/apps/photocraft).

### Documents and color

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| Bit depth | [8, 16 and 32 bits](https://getartcraft.com/apps/photocraft) | `image.mode.*`, `image.deep.*`, [deep.md](studio5/deep.md) | partial: selections, plug-ins and neural models use 8 bits for each channel |
| Color modes | [RGB, CMYK, Lab and Grayscale](https://getartcraft.com/apps/photocraft) | `image.mode.*`, also duotone, indexed color, bitmap and multichannel, [deep.md](studio5/deep.md) | complete |
| ICC color management | [Yes](https://getartcraft.com/apps/photocraft) | `studio5/color/`, `rune-app/src/display.rs`, [color.md](studio5/color.md) | partial: the stage uses the monitor profile (automatic on Linux and macOS, or an ICC file), but Windows needs the file, and a second monitor uses the same profile |
| Soft proofing | [Yes](https://getartcraft.com/apps/photocraft) | `studio5/color/`, with gamut warning, [color.md](studio5/color.md) | complete |

### Layers, masks and adjustments

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| Layers and masks | [Yes](https://getartcraft.com/apps/photocraft) | `layer.*`, `layer.layerMask.*`, [compositor.md](studio5/compositor.md) | complete |
| Adjustment layers | [16](https://getartcraft.com/apps/photocraft) | 16 types, `layer.adjustment.*`, [adjust.md](studio5/adjust.md) | complete |
| Layer styles | [Full set](https://getartcraft.com/apps/photocraft) | 10 kinds of effects, `layer.layerStyle.*`, [compositor.md](studio5/compositor.md) | complete |
| Smart objects | [Yes](https://getartcraft.com/apps/photocraft) | `layer.smartObjects.*`, [smart.md](studio5/smart.md) | partial: 16-bit and 32-bit documents keep their depth, but stack modes and Convert to Layers with a scale use 8 bits |
| Smart filters | [Yes](https://getartcraft.com/apps/photocraft) | `layer.smartFilters.*`, [smart.md](studio5/smart.md) | partial: some filters work with 8 bits in 16-bit and 32-bit documents (`warnings` names them) |

### Filters

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| Filters | [More than 70](https://getartcraft.com/apps/photocraft) | 135, `filter.*`, [filters.md](studio5/filters.md), [filter-gallery.md](studio5/filter-gallery.md) | complete |
| Live preview | [Yes](https://getartcraft.com/apps/photocraft) | `rune-app/src/dialogs/command.rs`, `filter_gallery.rs` | complete |

### Type, brushes and vectors

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| Type layers | [Yes](https://getartcraft.com/apps/photocraft) | `type.*`, [typography.md](studio5/typography.md) | partial: no correct shaping for Indic scripts, Khmer, Myanmar and Tibetan, and no vertical text on a path |
| Brushes | [Yes](https://getartcraft.com/apps/photocraft) | `brush.*`, `paint.*`, 56 brushes, ABR files, [stylus.md](studio5/stylus.md) | partial: the window uses the pressure and the tilt of a pen only if the events of Rune contain them. Nobody checked this with a pen |
| Vectors | [Yes](https://getartcraft.com/apps/photocraft) | `paths.*`, `layer.shape.*`, `layer.vectorMask.*`, SVG files, [vector.md](studio5/vector.md) | complete |

### Selection on the device

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| Selection of the subject | [On the device](https://getartcraft.com/apps/photocraft) | `image.ai.autoSubject`, `studio5/ai/subject.rs`, [ai.md](studio5/ai.md) | partial: a classical algorithm without a trained model, so it does not know objects |
| Selection of an object | [On the device](https://getartcraft.com/apps/photocraft) | `ai.selectObject`, `ai.refineObject`, [ai.md](studio5/ai.md) | partial: color models and a graph cut, without a trained model |
| Refinement of a mask | [Yes](https://getartcraft.com/apps/photocraft) | `ai.refineHair`, `rune-app/src/dialogs/select_mask.rs`, [ai.md](studio5/ai.md) | complete |

### Files

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| PSD and PSB | [Yes](https://getartcraft.com/apps/photocraft) | `file.open`, `file.export.exportPsd`, `file.psdInfo`, [psd.md](studio5/psd.md) | partial: type layers, smart objects, artboards, shapes, adjustments and styles can change. The file keeps vertical text, text on a path, slices, smart filters and warps with a grid, but the document cannot change them |
| Round trip of real PSD files | [134 of 135 files byte for byte](https://getartcraft.com/apps/photocraft) | 77 of 77 files byte for byte, `file.psdVerify`, [psd.md](studio5/psd.md#real-files) | complete. Note: our set has no PSB file, no CMYK or Lab file and no adjustment layer |

### Drawing and systems

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| GPU canvas | [Yes](https://getartcraft.com/apps/photocraft) | The GPU moves, scales and turns the picture as tiles, `rune-app/src/render.rs` | complete. Note: the compositor and the filters calculate the picture on the CPU |
| macOS | [Yes](https://getartcraft.com/apps/photocraft) | `.github/workflows/macos.yml`, [PACKAGING.md](PACKAGING.md) | partial: CI builds the program, runs its tests and makes `RattleCraft.app` and a DMG file. Nobody used it on a Mac with a display |
| Windows | [Yes](https://getartcraft.com/apps/photocraft) | `.github/workflows/ci.yml`, [PACKAGING.md](PACKAGING.md) | partial: CI builds the program, runs its tests and makes a ZIP file. Nobody used it on a Windows computer with a display. Direct printing does not work there |
| Linux | [Yes](https://getartcraft.com/apps/photocraft) | [PACKAGING.md](PACKAGING.md) | partial: only for x86-64. CI makes `.tar.gz` and `.deb` files, but nobody published a package |
| FreeBSD | [Yes](https://getartcraft.com/apps/photocraft) | The window and the engine use the code for Linux there, and Rune has code for FreeBSD | partial: nobody built or started the program on FreeBSD, and no CI job tests it |
| Web | [Yes](https://getartcraft.com/apps/photocraft) | `tools/build-web.sh`, [web.md](studio5/web.md) | complete. Note: CI builds the page and starts it in Chrome. Nobody used it in Firefox or Safari |

### Automation

| Function | PhotoCraft | RattleCraft | State |
|---|---|---|---|
| Program without a window | [Yes](https://getartcraft.com/apps/photocraft) | `rattlecraft-cli`, 12 subcommands, [cli.md](studio5/cli.md) | complete |
| JSON control channel | [Yes](https://getartcraft.com/apps/photocraft) | `rattlecraft-cli control` for a document without a window, `RattleCraft --control` for an open window, [cli.md](studio5/cli.md) | complete |
| MCP server | [Yes](https://getartcraft.com/apps/photocraft) | `rattlecraft-cli mcp`, 15 tools. With `--window`, the tools work in an open window, [mcp.md](studio5/mcp.md) | complete |

## Functions without a public statement for PhotoCraft

The public page of PhotoCraft does not name these functions. This does not show that PhotoCraft does
not have them.

| Function | RattleCraft | Known gaps |
|---|---|---|
| 3D layers | 34 commands, a renderer with materials, light, shadows and depth of field, texture painting, UV unwrap, saved cameras, GLB and OBJ files, `studio5/scene3d/`, [scene3d.md](studio5/scene3d.md) | No path tracer, no camera keyframes, no baked maps |
| Timeline | 50 commands, frame animation, video layers, keyframes, sound, GIF, APNG, WebP, AVI and MP4 files, `studio5/motion/`, [motion.md](studio5/motion.md) | An MP4 file from the own H.264 encoder has no sound. WebM and ProRes need the program ffmpeg |
| Printing | 9 commands, page setup, tiles, picture package, separations, PDF files, IPP printers, `studio5/print/`, [print.md](studio5/print.md) | No direct printing on Windows. Text and shapes are pixels in the PDF file |
| Plug-ins | `plugin.*`, packages for shaders, panels and other programs, `studio5/shader/plugins.rs`, [shader.md](studio5/shader.md) | The window saves installed plug-ins and shader presets, but `rattlecraft-cli` does not. A plug-in that starts a program has no sandbox. No Photoshop plug-ins |
| Shader virtual machine | A language for filters that runs on the CPU, 26 examples in `examples/plugins/`, `studio5/shader/`, [shader.md](studio5/shader.md) | It uses the 8-bit pixels of a layer |
| Proofs | 244 theorems in 3 suites in `verification/`. `antt` accepts all of them, without axioms, [verification.md](studio5/verification.md) | The theorems are about formulas. They do not prove the complete Rust code |
