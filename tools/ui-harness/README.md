# UI test harness

This directory compiles the unchanged files in `rune-app/src`, runs their tests and draws the user
interface into PNG files. It needs no window, no GPU and no network.

`rune/` and `rune-kit/` are **test doubles. They are not the Rune framework**, and they contain no
code of it. They were written only from the way `rune-app/src` uses the API. `API.md` lists every
function and type with the place that proves it. Use only this list in new UI code.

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
