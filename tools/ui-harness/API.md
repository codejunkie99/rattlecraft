# Proven API of the test doubles

The crates `rune` and `rune-kit` in this directory are **test doubles, not the Rune framework**.
They were written from the way `rune-app/src` uses the API. This list has the public functions and
types of the first version. Each entry has a use in the old UI, which was built with the real
framework. Later functions are not in this list. The build of the window with the real Rune checks
them.

The places are lines of the files in `rune-app/src` at commit `f97581d`, because newer commits
replace these files. Read one with `git show f97581d:rune-app/src/FILE`. "Uses" is the number of
matches of a text search, so it is approximate for short names.


## Functions in the crate root

| API | First use | Uses |
| --- | --- | ---: |
| `text(content: impl Into<String>) -> El` | `overlays.rs:283` | 241 |
| `row() -> El` | `overlays.rs:272` | 288 |
| `col() -> El` | `overlays.rs:268` | 103 |
| `el() -> El` | `overlays.rs:288` | 126 |
| `icon(icon: &'static Icon, size: f32) -> El` | `overlays.rs:643` | 19 |
| `canvas(shape: Shape) -> El` | `view.rs:1460` | 4 |
| `is_headless() -> bool` | `main.rs:286` | 1 |
| `time::Instant`, on the desktop the type of the standard library | `app.rs:11` | 1 |
| `set_app_id(id: &str)` | `main.rs:290` | 1 |

## `El`: identity and accessibility

| API | First use | Uses |
| --- | --- | ---: |
| `.key(impl Into<String>)` | `overlays.rs:273` | 130 |
| `.role(impl Into<String>)` | `overlays.rs:290` | 1 |
| `.help(impl Into<String>)` | `panels_pro.rs:459` | 16 |
| `.cursor(Cursor)` | `view.rs:613` | 2 |
| `.child(El)` | `overlays.rs:271` | 1233 |

## `El`: size and layout

| API | First use | Uses |
| --- | --- | ---: |
| `.w(f32)` | `overlays.rs:292` | 97 |
| `.h(f32)` | `overlays.rs:275` | 110 |
| `.size(f32, f32)` | `overlays.rs:360` | 64 |
| `.w_full()` | `overlays.rs:268` | 235 |
| `.h_full()` | `overlays.rs:304` | 36 |
| `.max_h(f32)` | `overlays.rs:293` | 3 |
| `.grow(f32)` | `panels_pro.rs:166` | 9 |
| `.gap(f32)` | `overlays.rs:268` | 261 |
| `.padding(f32)` | `overlays.rs:294` | 46 |
| `.px(f32)` | `overlays.rs:276` | 61 |
| `.py(f32)` | `overlays.rs:1074` | 2 |
| `.pt(f32)` | `panels_pro.rs:442` | 1 |
| `.mt(f32)` | `view.rs:629` | 2 |
| `.mr(f32)` | `view.rs:109` | 1 |
| `.my(f32)` | `view.rs:597` | 1 |
| `.center()` | `overlays.rs:318` | 71 |
| `.items_center()` | `overlays.rs:278` | 92 |
| `.items_end()` | `panels_studio2.rs:528` | 2 |
| `.justify_between()` | `overlays.rs:279` | 56 |
| `.justify_end()` | `overlays.rs:618` | 28 |
| `.flex_wrap()` | `overlays.rs:887` | 38 |
| `.wrap()` | `panels_fx.rs:316` | 1 |
| `.absolute(x: f32, y: f32)` | `overlays.rs:291` | 34 |
| `.scroll(ScrollSpec)` | `overlays.rs:299` | 4 |

## `El`: appearance

| API | First use | Uses |
| --- | --- | ---: |
| `.fill(Color)` | `overlays.rs:296` | 191 |
| `.hover(Color)` | `overlays.rs:280` | 62 |
| `.border(f32, Color)` | `overlays.rs:297` | 141 |
| `.border_sides([top, right, bottom, left], Color)` | `view.rs:261` | 18 |
| `.radius(f32)` | `overlays.rs:277` | 167 |
| `.shadow(dy: f32, blur: f32, Color)` | `overlays.rs:298` | 39 |
| `.clip_rounded(f32)` | `panels_fx.rs:350` | 25 |
| `.color(Color)` | `overlays.rs:283` | 260 |
| `.font(TextStyle)` | `overlays.rs:283` | 241 |
| `.shape(Shape)` | `panels_fx.rs:519` | 7 |
| `.pixels_fit(&Pixels, SurfaceFit)` | `panels_fx.rs:371` | 21 |
| `.image_filter(ImageFilter)` | `view.rs:1452` | 1 |

## `El`: input

| API | First use | Uses |
| --- | --- | ---: |
| `.hit()` | `overlays.rs:281` | 124 |
| `.inert()` | `overlays.rs:1067` | 21 |
| `.on_press(\|state\| ..)` or `.on_press(\|state, tx\| ..)` | `overlays.rs:282` | 439 |
| `.on_drag(\|state, drag: &mut Drag, tx\| ..)` | `panels_fx.rs:352` | 11 |
| `.on_wheel(\|state, wheel: WheelEvent, tx\| -> bool)` | `view.rs:1476` | 1 |
| `.on_magnify(\|state, pinch: MagnifyEvent, tx\| -> bool)` | `stage.rs` | 1 |
| `.on_pointer_move_local(\|state, event: PointerEvent, tx\| ..)` | `view.rs:1018` | 1 |

## Events

| API | First use | Uses |
| --- | --- | ---: |
| `Key::{Escape, Enter, Backspace}` | `main.rs:37` | 9 |
| `Key::Text(String)` | `main.rs:79` | 6 |
| `Key::Command(char)` | `main.rs:126` | 32 |
| `KeyEvent { key, mods }` | `main.rs:568` | 4 |
| `Mods { shift, alt, cmd, ctrl }`, `Mods::default()` | `main.rs:79` | 16 |
| `Drag { x, y, dx, dy, phase }` | `panels_studio4.rs:261` | 9 |
| `Drag::cancelled() -> bool` | `view.rs:1391` | 1 |
| `Phase::{Down, Move, Up}` | `panels_fx.rs:356` | 24 |
| `WheelEvent { dx, dy, x, y, precise }` | `view.rs:1476` | 1 |
| `MagnifyEvent { delta, x, y }` | `stage.rs` | 1 |
| `PointerEvent { x, y }` | `view.rs:1018` | 1 |
| `TextEdit::new(impl Into<String>)`, `.text` | `main.rs:590` | 43 |
| `Tx::open_file(FileDialogOptions, \|state, Result<Option<PathBuf>, String>, tx\| ..)` | `overlays.rs:690` | 1 |
| `FileDialogOptions::default()` | `overlays.rs:689` | 1 |

## Styles and pictures

| API | First use | Uses |
| --- | --- | ---: |
| `Color { r, g, b, a }` (linear sRGB) | `theme.rs:45` | 1 |
| `Color::{TRANSPARENT, WHITE}` | `overlays.rs:322` | 50 |
| `TextStyle::new(size: f32, weight: f32)` | `theme.rs:245` | 6 |
| `TextStyle::mono(self)` | `theme.rs:250` | 1 |
| `Cursor::{Default, Pointer, Grab, Crosshair, Text, ZoomIn}` | `view.rs:613` | 6 |
| `ColorScheme::Dark` | `main.rs:548` | 1 |
| `SurfaceFit::Fill` | `panels_fx.rs:371` | 21 |
| `ImageFilter::{Nearest, Linear}` | `view.rs:996` | 2 |
| `LineCap::{Butt, Round}` | `panels_fx.rs:521` | 68 |
| `ScrollSpec { stick_bottom: bool }` | `overlays.rs:299` | 4 |
| `Shape::new()` | `panels_fx.rs:520` | 11 |
| `Shape::line([x, y], [x, y], width, LineCap, Color)` | `panels_fx.rs:521` | 61 |
| `Shape::rect([x, y, w, h], Color)` | `view.rs:761` | 10 |
| `Shape::stroke_with(Vec<[f32; 2]>, closed: bool, width, LineCap, Color)` | `view.rs:853` | 7 |
| `Icon { name, view, body }` | `theme.rs:255` | 1 |
| `Pixels::new()` | `state.rs:547` | 21 |
| `Pixels::from_rgba(u32, u32, Vec<u8>)` | `state.rs:785` | 24 |

## Application and runtime

| API | First use | Uses |
| --- | --- | ---: |
| `AppSpec::new(title, (w, h), init, view)` | `main.rs:544` | 1 |
| `AppSpec { min_size, on_key, scenes, .. }` | `main.rs:295` | 1 |
| `App::new(AppSpec)` | `main.rs:547` | 1 |
| `App::color_scheme(ColorScheme)` | `main.rs:548` | 1 |
| `App::run()` | `main.rs:549` | 1 |
| `Cx::window_size() -> (f32, f32)` | `view.rs:2639` | 1 |
| `Env { system_dark, scale }` | `main.rs:582` | 1 |
| `Runtime::new(state, view, (w, h), Env)` | `main.rs:583` | 1 |
| `Runtime::frame(dt: f64) -> bool` | `main.rs:564` | 49 |
| `Runtime::find(&str) -> Option<(f32, f32)>` | `main.rs:561` | 10 |
| `Runtime::update(\|state, tx\| ..)`, without a result | `main.rs:569` | 27 |
| `Runtime::{pointer_down, pointer_move, pointer_up}(x, y)` | `main.rs:562` | 75 |
| `Runtime::state` (public field) | `main.rs:585` | 182 |
| `Runtime::invalidate()` after a direct change of `state` | `e2e.rs` | 1 |
| `Runtime::{pointer_down_with, pointer_move_with, pointer_up_with}(x, y, PointerKind, id, Option<PointerMetrics>)` | `e2e.rs` | 4 |
| `Runtime::physical_input(PhysicalInput::Modifiers(Mods))` | `layers.rs` | 7 |
| `Runtime::use_clipboard(&MemoryClipboard)`, `clipboard::memory()`, `MemoryClipboard::{content, set_content}` | `e2e.rs` | 1 |
| `Runtime::drop_files(Vec<PathBuf>, Option<(f32, f32)>)` | `e2e.rs` | 2 |

## Crate `rune_kit`

| API | First use | Uses |
| --- | --- | ---: |
| `Kit::neutral(dark: bool)` | `view.rs:2640` | 1 |
| `TextInput::new(&TextEdit)` | `overlays.rs:533` | 15 |
| `TextInput::placeholder(&str)` | `overlays.rs:534` | 15 |
| `TextInput::on_edit(\|state\| -> &mut TextEdit)` | `overlays.rs:535` | 15 |
| `TextInput::build(&Kit) -> El` | `overlays.rs:536` | 15 |

## How the stand-in behaves where the old UI gives no proof

These rules are decisions of the test double. The real framework can be different.

- `col()` puts children below each other, `el()` and `row()` next to each other, as in Rune. Boxes
  without a size get the cross size of the parent. Text and icons keep their own size.
- A vertical scroll area must be a `col()`. In an `el()`, the content gets the height of the area,
  and then nothing can scroll. This is also the behavior of Rune.
- A border takes no space. Children do not shrink: they overflow. An element with `grow` gets the
  rest of the space, and its content has no influence on this size.
- `wrap()` on a `text` breaks lines. The old UI uses `wrap()` only once, on a row whose children fit
  on one line, so **line breaks in a text are not proven**. Use `flex_wrap()` for rows.
- The innermost element with a handler gets a press. Its ancestors get nothing. `on_press` runs at
  the release if the pointer is still on the element.
- `Drag::dx` and `Drag::dy` are the distance from the press, as in the real source (`rune-el/src/el/handlers.rs:101`).
- `Icon::body` can have `path`, `rect`, `circle`, `ellipse`, `line`, `polyline` and `polygon`. The
  old UI proves only `path`, `rect`, `circle` and `ellipse`. An other element gives a panic. Repeat
  `fill`, `stroke`, `stroke-width` and the caps on each element: attributes of a parent do not exist.

## Animation

The old UI uses **no animation API**: no transition, opacity, translate, scale, timer or repaint
request. `rune-app/Cargo.lock` names a crate `rune-motion`, but no source file uses it, so its
functions are not known and the stand-in has none.

The proven parts that can carry an animation are `std::time::Instant` in the state (the old
`state.rs` uses it), `absolute(x, y)` for a position, `size` for a scale and the alpha of `Color`
for opacity. A view can calculate an eased value from the elapsed time. It is not proven that the
real framework draws a new frame without an input event, so each animation must also look correct
in its end state.

## Functions from the real source

The table at the top has a proof in the old UI for each function. The functions below were added later. Their
signatures come from the real source (`crates/` in the Rune repository, branch `dev`, read on 2026-12-21).

| Function | Source | In the harness |
| --- | --- | --- |
| `El::press_scale` | `rune-el/src/el/visuals/interaction.rs:160` | no effect |
| `El::hover_motion` | `rune-el/src/el/visuals/motion.rs:396` | no effect |
| `El::transition`, `El::transition_motion` | `rune-el/src/el/motion.rs:461` | no effect |
| `El::instant_changes` | `rune-el/src/el/motion.rs:411` | no effect |
| `El::animated_height_auto` | `rune-el/src/el/layout/animated.rs:65` | open: the height of the content, closed: 0 |
| `El::pixels`, `El::pixels_tile` | `rune-el/src/el/visuals/image.rs:11` | drawn |
| `El::pixels_wrap`, `PixelsWrap` | `rune-el/src/el/visuals/image.rs:58`, `rune-image/src/place.rs:253` | drawn |
| `El::shader`, `ElementShader::new`, `ElementShader::clock` | `rune-el/src/el/shader.rs:310` | no effect |
| `El::transform_matrix`, `El::origin` | `rune-el/src/el/visuals/motion.rs:110` | drawn, but the pointer does not follow the matrix |
| `Pixels::update_rects` | `rune-image/src/pixels/update.rs:314` | drawn |
| `Curve::tween`, `Easing::cubic`, `Anim`, `Transition` | `rune-motion/src/curve.rs`, `easing.rs`, `transition.rs` | no effect |
| `Tx::instant`, `Tx::animated` | `rune-el/src/el/tx.rs:681` | no effect |
| `Cx::reduced_motion` | `rune-el/src/runtime/cx.rs:620` | no effect |
| `Cx::is_reduced_motion`, `Cx::window_focused` | `rune-el/src/runtime/cx.rs:770`, `:737` | always false, always true |
