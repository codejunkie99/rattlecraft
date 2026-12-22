# UI test harness

This directory compiles the unchanged files in `rune-app/src`, runs their tests and draws the user
interface into PNG files. It needs no window, no GPU and no network.

`rune/` and `rune-kit/` are **test doubles. They are not the Rune framework**, and they contain no
code of it. They were written from the way `rune-app/src` uses the API. `API.md` lists the functions
and types of the first version. When new UI code uses another function of Rune, add it to the double,
and also compile the window with the real Rune.

## Commands

Run them from the root of the repository.

```sh
cargo build --offline --manifest-path tools/ui-harness/Cargo.toml
cargo test  --offline --manifest-path tools/ui-harness/Cargo.toml --workspace

B=tools/ui-harness/target/debug/ui-harness
$B list                                          # the names of all scenes
$B render default --out out --scale 2            # writes out/default.png
$B render all --out out --size 1440x900 --scale 1
$B tree default                                  # one JSON object for each element
```

The scenes come from `AppSpec::scenes` in `rune-app/src/main.rs`.

## Scripts

A script is a text file with one JSON object for each line. Each object is one action, and `shot`
writes a picture after the action.

```sh
$B script steps.jsonl --out out --scene default --scale 2
```

```json
{"press": "btn-export", "shot": "export"}
{"key": "Escape"}
{"key": "x", "mods": ["cmd", "shift"], "shot": "liquify"}
{"hover": "Layers", "shot": "hover"}
{"drag": "canvas-artboard", "at": [100, 100], "by": [80, 40], "steps": 8}
{"wheel": "layers-scroll", "dy": 120}
{"press": "field"}
{"type": "some text"}
{"wait": 0.5}
{"file": "examples/sierra_dusk.png"}
```

A label is a key, then a visible text, then a help text. `at` is a position in the element; the
default is its center. `[x, y]` instead of a label is a position in the window. `file` prepares the
answer of the next file dialog. `"cancel": true` ends a drag without a release.

## Layout report

```sh
$B report all --size 1440x900 --json report.json
```

| Check | Finding |
| --- | --- |
| `text-fit` | A text needs more space than its box has, or it is cut at the right side. |
| `outside-parent` | An element is outside its parent. Absolute children are not checked. |
| `overlap` | Two neighbors in a row or a column cover each other. |
| `small-target` | A target for the pointer is smaller than 24x24 px. |
| `contrast` | The contrast between a text and the picture below it is lower than 4.5:1. |
| `no-label` | A target has no text and no `help`. |
| `duplicate-key` | Two elements have the same key. |
| `missing-glyph` | The fonts in `assets/fonts` do not have a character. |

## Directories

| Path | Content |
| --- | --- |
| `app/` | A crate without code. Its program is `rune-app/src/main.rs`. |
| `rune/` | Element builder, layout, text, painter, runtime and command line. |
| `rune-kit/` | `Kit` and `TextInput`. |
| `API.md` | The proven API. |

## Input events in a test

```rust
let env = Env { system_dark: true, scale: 1.0 };
let mut rt = Runtime::new(AppState::new(true), view::view, (1440.0, 900.0), env);
rt.frame(0.0); // the first layout; `find` needs it

let (x, y) = rt.find("btn-export").unwrap(); // the center of the element with this key
rt.pointer_down(x, y);
rt.pointer_up(x, y);                         // `on_press` runs here
rt.frame(1.0 / 60.0);                        // the new state becomes visible

rt.pointer_down(x, y);                       // a drag: Phase::Down, Move, Up
rt.pointer_move(x + 40.0, y);
rt.pointer_up(x + 40.0, y);

// A key goes directly to the function of `AppSpec::on_key`.
let event = KeyEvent { key: Key::Command('x'), mods: Mods { shift: true, ..Mods::default() } };
rt.update(|state, tx| on_key(state, &event, tx));
rt.frame(1.0 / 60.0);
```
