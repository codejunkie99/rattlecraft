# UI test harness

## Purpose

`tools/ui-harness` compiles the unchanged files in `rune-app/src`, runs their tests and draws each
scene of the user interface into a PNG file. It needs no window, no GPU and no network.

The crates `tools/ui-harness/rune` and `tools/ui-harness/rune-kit` are **test doubles, not Rune**.
They contain no code of Rune. They were written from the way `rune-app/src` uses the API, and from
the pictures in `docs/screenshots`. A successful build here is not a proof that the user interface
compiles with the real framework. The build with the real Rune is a separate check. See
[`PACKAGING.md`](../PACKAGING.md) and the [test report](../TEST_REPORT.md).

`tools/ui-harness/API.md` lists the functions and types of the first version of the doubles, with the
place in the old user interface that uses each one.

## Commands

Run them from the root of the repository.

```sh
cargo build --offline --manifest-path tools/ui-harness/Cargo.toml
cargo test  --offline --manifest-path tools/ui-harness/Cargo.toml --workspace

B=tools/ui-harness/target/debug/ui-harness
$B list
$B render default --out out --scale 2
$B render all --out out --size 1440x900 --scale 1
$B tree default
$B script steps.jsonl --out out --scene default --scale 2
$B report all --json report.json
```

`tree` prints one JSON object for each element: identifier, box, text, font, colors and events.
The scenes come from `AppSpec::scenes`. `tools/ui-harness/README.md` shows how a test sends
presses, drags and keys. It also has the format of a script and the list of the checks in the
layout report.

## Session state

The harness adds nothing to the session. It creates the state with the `init` function of
`AppSpec`, runs the function of the scene and calls the view.

## File formats

The pictures are PNG files with 8 bits for each channel. Their size is the window size multiplied
by the scale.

## Checks

- Text widths are equal to the widths of HarfBuzz (through Pillow) within 0.01 px for four texts.
- 261 texts of eight pictures in `docs/screenshots` (2880x1800: `ai_studio`, `default`,
  `print_queue`, `proofs`, `shader_lab`, `studio_3d`, `sym_paint`, `timeline`) were compared with
  the harness. All have the correct horizontal device pixel. The rule for the baselines gives the
  correct vertical device pixel for 253 of them, and the other eight differ by one pixel. The
  vertical result was calculated from the shifts that a trial build had, not measured again with
  the final build.
- With the first version of the layout, before the rule for the baselines, 0.8 % to 1.4 % of the
  pixels in these eight pictures differed by more than 8 of 255 levels, and the mean difference was
  0.4 to 1.0 levels.

- **Comparison with the real Rune.** The window was compiled with Rune (commit `22b484a2`) on Linux. This program drew all
  172 states of `scenes.rs` with 1440x900 pixels, without a display and without a graphics processor. A pixel differs
  when a channel has a difference of more than 40 of 255 levels. In 170 states, less than 1 % of the pixels differ from
  the pictures of the harness. The two other states:

  | State | Pixels with a difference | Cause |
  | --- | ---: | --- |
  | `rotated` | 23 % | Without a graphics processor, Rune does not turn the view |
  | `menu` | 2.1 % | The menu got a new entry between the two pictures |

  This Rune was a copy with other dependency lines in its `Cargo.toml` files, and the compiler was Rust 1.97. The
  official version is Rust 1.99.1 with the unchanged source.

## Performance

Measured with the dev profile on a shared machine with four cores: `render all --scale 2` writes 56
pictures with 2880x1800 pixels in 103 s of real time and 56 s of processor time.

## Limits

- The real framework aligns horizontal strokes of letters with the pixel grid (hinting). The
  harness does not, so its small text looks a little softer.
- The monospace font in the reference pictures has a different "4". The harness uses the JetBrains
  Mono file in `assets/fonts`. The widths are equal.
- The text input has no ring and no shadow.
- `Cursor` and `ColorScheme` are recorded, but they do not change the picture.
- There is no animation API, because the old user interface proves none. See `API.md`.
