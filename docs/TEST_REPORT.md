# Test report

This page has the results of the checks of this version. All checks ran on 22 December 2026 on a virtual computer with Linux
x86-64, 4 processor cores, 16 GB memory, Rust 1.97 and Python 3.13. The computer has no graphics processor, no display, no
printer and no sound.

The numbers of the engine come from the CI run with commit `188bea2`, and the numbers of the window from the version after it.
The other numbers come from the last complete local run with commit `4770ea9`.

## Summary

| Check | Result |
|---|---|
| Tests of the engine | 2,142 passed, 0 failed, 14 do not run by default (2,156 in total) |
| Tests of the window with the test double of Rune | 441 passed, 0 failed (441 in total) |
| The same tests of the window with the real Rune, without a display | 441 passed, 0 failed |
| Tests of the command-line program (`tests/cli.rs`) | 14 passed, 0 failed |
| Tests of the MCP server (`tests/mcp_server.rs`) | 6 passed, 0 failed |
| Comparison of the theorems with the engine (`tests/verification_formulas.rs`) | 33 passed, 0 failed |
| MCP server from Python (`tests/test_mcp.py`) | PASS: 15 tools and 1007 commands, files only in the write root |
| Real Photoshop files | 77 of 77 files have the same bytes after open and save |
| Window with the real Rune | 173 of 173 states drawn without an error. In 172 states, less than 0.6 % of the pixels differ from the test double. The state `rotated` needs a graphics processor |

## Engine

| Area | Tests | Area | Tests | Area | Tests |
|---|---:|---|---:|---|---:|
| `filters` | 168 | `stylus` | 77 | base engine | 14 |
| `print` | 120 | MCP server | 76 | `outline` | 8 |
| `photo` | 118 | `warp` | 76 | `descriptor` | 4 |
| `select` | 104 | `transform` | 71 | `edit` | 3 |
| `layout` | 98 | `motion` | 69 | `zip` | 3 |
| `retouch` | 91 | `automate` | 68 | `blend` | 2 |
| `adjust` | 88 | `psd` | 63 | `mask_link` | 2 |
| `formats` | 88 | `neural` | 62 | `once` | 2 |
| `scene3d` | 88 | `compositor` | 60 | `params` | 2 |
| `vector` | 88 | `color` | 55 | studio5 (common parts) | 2 |
| `deep` | 83 | `project` | 54 | `clock` | 1 |
| `ai` | 82 | `typography` | 37 | `memory_files` | 1 |
| `smart` | 81 | `shader` | 32 |  |  |

The 14 tests that do not run by default measure times or write sample files.

## Window

The tests run two times: with the test double of Rune in `tools/ui-harness`, and with the real Rune. Rune runs the window
without a display for a test. The end-to-end test `a_person_uses_the_complete_window` works like a person, with the pointer, the
keys and the menus. It has 23 steps:

1. Layers with menus and keys
2. Painting tools change pixels and make one step for each stroke
3. Source tools: clone, heal, patch, red eye, history
4. Move, nudge and view
5. Selections
6. Fill, gradient, sample and measure
7. Vector tools and type
8. Adjustment layers and fill layers
9. A filter preview does not change the document
10. Image size, canvas size and crop
11. Export, save and open
12. Search, menus and appearance
13. History
14. Smart objects, actions and variables
15. Motion, scene, print and shaders
16. The pen changes the stroke and its end erases
17. The mouse makes a line with the same width everywhere
18. The wheel scrolls a list and zooms the picture
19. A message does not cover an open menu
20. The timeline plays with the clock of the window
21. The arrow keys and Delete work
22. The list of a tool group does not cover the rail
23. Pictures and files come from other programs

Other tests of the complete window:

- `each_command_works_or_gives_a_reason` starts each command of the menus. It cancels its window, and then it confirms the window.
- `undo_brings_back_the_picture_after_each_command` compares the picture before a command with the picture after Undo.
- `each_scene_and_each_tool_draws_in_each_window_size` draws 173 states and uses each tool, in three window sizes.
- `each_window_opens_and_cancel_changes_nothing` opens the window of each command with parameters.

## Real Photoshop files

77 files come from the packages `psd` 0.3.5 (crates.io) and `pytoshop` 1.2.1 (PyPI). See
[`psd.md`](studio5/psd.md#real-files).

| Check | Result |
|---|---|
| Open and save without a change | 77 of 77 files have the same bytes |
| The command `file.save` | 77 of 77 |
| One change, Undo, and save | 77 of 77 |
| Our picture and the picture in the file | 71 of 75 have a mean difference below 0.2 of 255 levels |

The largest mean differences: `layer_params.psd` 1.06, `layer-larger.psd` 1.00, `layer_comps.psd` 0.75, `transparentbg.psd` 0.73.

## Checks with other programs

| Program | Files | Result |
|---|---|---|
| poppler (`pdfinfo`, `pdftoppm`) | 27 sample files of the PDF writer | All pages open without a message |
| poppler (`pdfimages`) | The pictures in these files | RGB pictures and pictures with an ICC profile are equal to the source. 16-bit pictures differ by at most 1 level, JPEG pictures by at most 2 levels |
| Pillow | BMP, PNG, PSD, QOI, TGA, TIFF and WebP files | Equal to the source |
| Pillow | JPEG files | At most 1 of 255 levels |
| ImageMagick | PPM files | Equal to the source |

## Linux, macOS, Windows and the browser

The workflow `.github/workflows/ci.yml` builds the engine and the window on Linux, macOS and Windows, runs all their tests, and makes
the packages. It also builds the web page and starts it in Chrome. The checks of a commit on GitHub show the result for each system.

Results of the tests of the window with the real Rune, with commit `188bea2`:

| System | Tests | Packages |
|---|---|---|
| Linux x86-64 | 440 passed, 0 failed | `.tar.gz` and `.deb`, 41 MB each. The program has 103 MB |
| Windows x86-64 | 439 passed, 0 failed. One test is only for Linux and macOS | ZIP, 40 MB |
| macOS, Apple processor | 440 passed, 0 failed | `RattleCraft.app` and a ZIP file. The DMG file failed, and `tools/make-dmg.sh` corrects this |

The first complete run on Windows, with commit `f663046`, passed 2,134 of 2,136 tests of the engine and 427 of 437 tests of the
window. The later commits correct these errors. One of them was an error of the program: a project had the path of a linked file with
`\`, so a Mac could not find the file. The others were errors of the tests.

## Proofs

`tools/verify-antt.sh` ran the programs `antt` and `antt-core` on all files in `verification/`:

| Item | Result |
|---|---|
| Declarations of RattleCraft | 305 accepted, 0 rejected, 0 with holes, in 20 modules |
| All libraries together | 3,906 declarations accepted, 0 rejected, in 141 modules |
| `rattlecraft_verified_suite` (38 theorems) | passed, rests on 1,444 items, no axioms |
| `rattlecraft_remaining_suite` (62 theorems) | passed, rests on 1,488 items, no axioms |
| `studio_v5_suite` (144 theorems) | passed, rests on 1,765 items, no axioms |

`tools/check_proofs.py` tested the 244 theorems with 7,606,962 samples and found no error. The Rust test compares the
formulas with 50 functions of the engine.

## Checks of the repository

| Check | Result |
|---|---|
| `tools/check_crates.py` | `crates.txt`, `BUILD.bazel` and the tool agree with 17 crates |
| `tools/rattle_to_rust.py --check` | The 16 files in `rt_core` are equal to the output of the tool |
| `cargo fmt --check`, both workspaces | No difference |
| Compiler warnings, all targets and tests | None |
| `bash -n tools/*.sh`, and the syntax of `ci.yml` | No error |
| `rune bundle` with the settings in `rune-app/Cargo.toml` | Packages for Linux (`.tar.gz`, `.deb`), macOS (`.app`, ZIP) and Windows (ZIP), made on Linux to check the settings |

## Not checked

- Nobody used the program on a computer with a display. The tests, the real window and the web page ran without a display.
- Nobody used a real pen, a real printer or a loudspeaker.
- Nobody opened a file of RattleCraft in Photoshop.
- Nobody used the web page in Firefox or Safari.
- Nobody compared the speed with Photoshop. [`BENCHMARK.md`](BENCHMARK.md) has the steps.

## How to repeat the checks

```bash
cargo test --locked --manifest-path rust-engine/Cargo.toml
cargo test --locked --workspace --manifest-path tools/ui-harness/Cargo.toml
cargo build --release --locked --manifest-path rust-engine/Cargo.toml
python3 tests/test_mcp.py
RATTLECRAFT_PSD_CORPUS=<folder with PSD files> cargo test --manifest-path rust-engine/Cargo.toml psd::corpus -- --nocapture
./tools/verify-antt.sh
```

[`studio5/verification.md`](studio5/verification.md) has the setup for the proofs, and [`PACKAGING.md`](PACKAGING.md) has the
setup for the real window.
