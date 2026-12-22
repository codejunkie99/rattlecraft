# UI design

This document describes the desktop user interface in `rune-app/src`. Read it before you add a panel, a dialog, a tool or a
control. The values come from the code. If a value here and a value in the code are different, the code is correct.

## 1. Principles

1. **The picture is the most important part.** All surfaces are neutral gray, so that they do not change how a person sees
   colors. Only data has other colors, for example swatches and the color of an action.
2. **The frequency of use decides about motion.** An operation that a person does many times each hour has no motion.
   An operation that starts with a key has no motion. Section 9 has the values.
3. **There is one accent.** It marks selection, focus, switches and slider values. The main button of a view is not in the
   accent color. It is light on dark palettes and dark on light palettes.
4. **Text is easy to read.** The contrast between text and its surface is at least 4.5:1. The accent has at least 3:1
   against a panel. A unit test in `ui/tokens.rs` checks all palettes.
5. **Gray levels show depth.** The order is stage, chrome, panel, raised. Shadows are only on popovers and dialogs.
6. **A change is visible immediately.** A dialog that changes pixels shows a preview on the picture.
7. **One gesture is one undo step.** Cancel gives the document back without a change.
8. **Text is short and clear.** Labels use sentence case. Buttons use verbs. An error says what happened and what the person
   can do.

## 2. Colors

`ui/tokens.rs` has four palettes. `Palette::theme()` gives the `Theme` with these colors. No other file has a literal color of
the interface. A percentage is the opacity of a transparent layer.

| Name | Use | Dark | Medium | Gray | Light |
| --- | --- | --- | --- | --- | --- |
| `stage` | Area around the picture | `#151515` | `#282828` | `#9a9a9a` | `#d3d3d3` |
| `chrome` | Bars and rails | `#1c1c1c` | `#363636` | `#c9c9c9` | `#f3f3f3` |
| `panel` | Dock and lists | `#212121` | `#3c3c3c` | `#d2d2d2` | `#fafafa` |
| `raised` | Popovers, dialogs, task bar | `#282828` | `#444444` | `#e0e0e0` | `#ffffff` |
| `control` | Fields and secondary buttons | `#2c2c2c` | `#494949` | `#c2c2c2` | `#ececec` |
| `control_hover` | The same, with the pointer over it | `#353535` | `#535353` | `#b7b7b7` | `#e2e2e2` |
| `hover` | Layer over a row or a quiet button | white 5.5 % | white 6 % | black 5 % | black 4.5 % |
| `press` | Layer for a button that is on | white 9 % | white 10 % | black 10 % | black 8 % |
| `selection` | Selected row | `#5b8def` 20 % | `#6e9ef6` 24 % | `#265cc4` 17 % | `#2f6bdd` 13 % |
| `line` | Thin line between areas | white 7 % | white 7.5 % | black 11 % | black 9 % |
| `line_strong` | Border of popovers and controls | white 12 % | white 14 % | black 20 % | black 15 % |
| `text` | Main text | `#ececec` | `#f2f2f2` | `#161616` | `#1a1a1a` |
| `text2` | Labels and icons | `#b4b4b4` | `#d6d6d6` | `#363636` | `#4b4b4b` |
| `text3` | Hints and secondary data | `#949494` | `#b9b9b9` | `#4a4a4a` | `#666666` |
| `accent` | Switch, slider, selection mark | `#5b8def` | `#6e9ef6` | `#265cc4` | `#2f6bdd` |
| `accent_hover` | Accent with the pointer over it | `#6d9af2` | `#83acf8` | `#1f50ae` | `#265cc4` |
| `accent_text` | Accent for text and icons | `#8fb2f8` | `#c3d6fd` | `#173c84` | `#2459bd` |
| `on_accent` | Text on the accent | `#0d1424` | `#0d1424` | `#ffffff` | `#ffffff` |
| `danger` | Errors, recording | `#e87f7a` | `#f5a6a1` | `#94221d` | `#b8342e` |
| `ok` | Success | `#6cc495` | `#86d6aa` | `#145636` | `#22704a` |
| `primary` | The one main button | `#ececec` | `#f2f2f2` | `#1c1c1c` | `#1c1c1c` |
| `primary_hover` | The same, with the pointer over it | `#ffffff` | `#ffffff` | `#000000` | `#000000` |
| `on_primary` | Text on the main button | `#161616` | `#1c1c1c` | `#fafafa` | `#fafafa` |
| `knob` | Knob of a switch or slider | `#f2f2f2` | `#f7f7f7` | `#ffffff` | `#ffffff` |
| `track` | Track of a switch that is off | `#3b3b3b` | `#5a5a5a` | `#a6a6a6` | `#cfcfcf` |
| `shadow` | Shadow of raised surfaces | black 45 % | black 42 % | black 24 % | black 18 % |
| `scrim` | Layer behind a modal dialog | black 42 % | black 40 % | black 26 % | black 24 % |

The lowest contrast of `text`, `text2` and `text3` on `chrome`, `panel`, `raised` and `control`:

| Palette | Lowest contrast | Pair |
| --- | --- | --- |
| Dark | 4.60 | `text3` on `control` |
| Medium | 4.59 | `text3` on `control` |
| Gray | 4.98 | `text3` on `control` |
| Light | 4.86 | `text3` on `control` |

## 3. Type

The interface uses Inter. JetBrains Mono is only for code. Sizes are in logical pixels.

| Name | Size | Weight | Use |
| --- | --- | --- | --- |
| `TY` | 12 | 450 | Labels, values, menu rows |
| `TY_MED` | 12 | 500 | Buttons, panel titles, section titles |
| `TY_SEMI` | 12 | 600 | Text that must be stronger than `TY_MED` |
| `TY_SMALL` | 11 | 450 | Hints and paragraphs |
| `TY_SMALL_MED` | 11 | 500 | Small text that is stronger |
| `TY_TITLE` | 13 | 600 | Title of a dialog |
| `TY_HEAD` | 15 | 600 | Large title |
| `TY_CODE` | 12 | 450 | Code, in JetBrains Mono |

`ui/measure.rs` calculates the width of a text, because the framework does not report it to the view. Use `measure::fit` for
names and `measure::fit_middle` for file names and paths. The end of a path is important, so that function removes the middle.

## 4. Sizes

All sizes are in `tokens::size`, in logical pixels. The grid is 4 pixels.

| Name | Value | Use |
| --- | --- | --- |
| `TITLE_H` | 40 | Height of the title bar |
| `OPTIONS_H` | 40 | Height of the options bar |
| `TABS_H` | 32 | Height of the document tabs |
| `STATUS_H` | 24 | Height of the status bar |
| `TOOLS_W` | 44 | Width of the tool rail |
| `DOCK_W` | 288 | Width of the dock |
| `RAIL_W` | 40 | Width of the panel rail |
| `RULER` | 18 | Width of a ruler |
| `DOCK_TOP_H` | 360 | Largest height of the upper panel |
| `HEADER_H` | 36 | Height of a panel header |
| `ROW_H` | 36 | Height of a slider or list row |
| `PAD` | 12 | Inner space of panels |
| `FIELD_H` | 24 | Height of a field |
| `BUTTON_H` | 28 | Height of a button |
| `MENU_ROW_H` | 26 | Height of a menu row |
| `R_FIELD` | 5 | Corner of fields and rows |
| `R_BUTTON` | 6 | Corner of buttons |
| `R_POPOVER` | 9 | Corner of popovers |
| `R_DIALOG` | 12 | Corner of dialogs |

The width of the content of a panel is `panels::W`. This is `DOCK_W` minus 1 minus 2 times `PAD`, which is 263. The timeline has
a height of 232 (`shell::TIMELINE_H`).

## 5. Window

The first size of the window is 1440 x 900. The smallest size is 1080 x 680.

```text
+--------------------------------------------------------------------------+
| title bar: menus, name of the document, main commands               40   |
+--------------------------------------------------------------------------+
| options bar: controls of the active tool, or a dialog with Place::Bar 40 |
+----+-------------------------------------------------+-----------+-------+
| to | document tabs                              32   | upper     | rail  |
| ol +-------------------------------------------------+ panel     | with  |
| ra |                                                 | max. 360  | one   |
| il | stage                                           | or 50 %   | but-  |
|    |                                                 +-----------+ ton   |
| 44 |             [ task bar ]                        | Layers    | for   |
|    +-------------------------------------------------+ Channels  | each  |
|    | timeline (only when it is open)           232   | Paths 288 | panel |
+----+-------------------------------------------------+-----------+--- 40-+
| status bar                                                          24   |
+--------------------------------------------------------------------------+
```

`shell::areas` calculates all rectangles from the size of the window. Handlers use the same function, so that they know where
the stage is. When the view is clean, the stage uses the complete window.

The rail selects the upper panel. A second press on the same button closes the panel, and the layers get its space. The upper
panel is in a scroll area with 12 pixels of space at both sides. The lower panels have their own scroll area and a fixed
footer.

## 6. Components

The components are methods of `Ui` in `ui/kit.rs`. Do not draw a control again in a panel.

| Component | Size | States |
| --- | --- | --- |
| `icon_btn` | 28 x 28, icon 16 | Idle, pointer over it (`hover`), on (`press`, icon in `text`), disabled (icon at 45 %, no press) |
| `icon_btn_sm` | 24 x 24, icon 14 | The same |
| `btn` | Height 28, width of the text plus 24 | `Primary`, `Secondary`, `Quiet`. Each can be idle, on or disabled |
| `action_btn` | Height 28 | Icon and text without a background, `hover` |
| `switch`, `switch_row` | 28 x 16 in a row of 32 | On (`accent`), off (`track`). The complete row reacts |
| `segmented` | Height 26, options 22 | One option is on. `segmented_icons` is the same with icons |
| `num_field` | Height 24 | Idle, drag to the side, one step with the wheel, text field after a press |
| `slider` | Height 36 (`ROW_H`) | Drag on the row, press the value to type, press the name two times for the default value |
| `select_field` | Height 24 | Closed, open. Use `select_inline` in areas that scroll and `select_at` only in areas that do not |
| `check_row` | Height 26 | With or without a check mark |
| `input` | Text field | Uses a `TextEdit` in the state |
| `prop_row` | Height 32 | Name on the left, control on the right |
| `panel_header` | Height 36 | Name on the left, buttons on the right |
| `section` | Height 28 | Title of a group |
| `popover`, `card` | Free | A press outside a popover closes it. Escape closes it too |
| `empty` | Text width 208 | Says what the panel is for, with one action |

Each control has a key, a role, a color for the pointer, and a tooltip (`help`) if it has no text.

## 7. Rules

### Panels

- A panel shows the state of the engine and sends commands. It does not keep a second copy of document data.
- `State` has only what the panel remembers itself: what is open, a filter text, the selected row.
- The panel does not stop with an error if the document has no layer, a group as the active layer, or a size of 1 x 1.
- A long list shows a limited number of rows, because each row is an element of the window.
- A color strip is a picture with one row of pixels. Show it with `SurfaceFit::Stretch`. `SurfaceFit::Fill` keeps the
  proportions, so it shows only the color in the middle.
- The Libraries panel shows its presets in groups. At the start, only the first group is open. A group with a new preset opens.
- A button that does its work with the default values calls `AppState::run_now`. `AppState::run` opens a window if the command
  has parameters and the caller gives none. A command that has only an optional name runs at once.
- A panel with a fixed footer sets its own height, for example the Actions panel. All other panels let the dock scroll.

### Dialogs

`Dialog::place` selects the position. The frame has 16 pixels of space at the sides, a title of 44 pixels and a footer of 52
pixels. The sizes in `Place` are the sizes of the content.

| Place | Position | Use |
| --- | --- | --- |
| `Modal` | In the middle, in front of the scrim | Settings that need no view of the picture |
| `Inspector` | Right side of the stage, 12 pixels from its edges | Adjustments and filters with a preview |
| `Workspace` | Instead of the dock and the rail | Work with many controls |
| `Bar` | In the options bar | Work directly on the picture |
| `Plain` | In the upper part of the window | A window that needs no title and no buttons |

- Enter runs `confirm`. Escape and the Cancel button run `cancel`.
- A press beside a `Modal` does not close it, because a person can lose settings. A press beside a `Plain` dialog closes it.
- `confirm` returns `false` when there is a problem. The dialog stays open and shows the text of the error.
- After `confirm` there is one undo step. After `cancel` the document has no change.

### Tools

- A tool gets a `StageInput` for each event of a drag. It must go back to the state before the drag if `cancelled` is true.
- A drag shorter than three pixels is a press (`moved` is false).
- Lines and handles are in `overlay`. They are above the picture and do not change it.
- The final change of a tool or a dialog is a command of the engine. So type, shapes and smart objects stay editable, and a
  document with 16 or 32 bits keeps its exact values. Only the preview during a drag can change the 8-bit pixels directly,
  and it ends before the command runs.
- If a person cancels a drag, call `cancel_step`. It goes back and leaves no step for Redo.
- The list of a tool group does not cover the rail. So one press selects another tool, also while the list is open.
- The options bar has only the controls that a person changes often.

### Keys during a drag

`st.tools.keys` has the modifier keys of the active drag: `press` (at the start), `now`, and `later()` (pressed after the
start). The help window *Keyboard shortcuts* has the same list in `dialogs/shortcuts.rs`. Change both together.

| Tool | Shift | Alt | Ctrl or Cmd | Double press |
| --- | --- | --- | --- | --- |
| All selection tools, at the start | Add | Remove (with Shift: common part) | – | – |
| Marquee, object selection, during the drag | Equal sides | From the center | – | – |
| Polygonal lasso | Steps of 45° | – | – | Close the shape |
| Shapes, crop | Equal sides, or the same proportions | From the center | – | – |
| Line, gradient, ruler | Steps of 45° | Line: from the center. Gradient: take a color | – | – |
| Pen | Steps of 45° | One handle. On a point: make a corner | Direct selection | End the path |
| Brush, pencil | Straight line from the last stroke | Take a color | – | – |
| Clone stamp, healing brush | Straight line from the last stroke | Set the source | – | – |
| Dodge, burn, blur, sharpen | Straight line from the last stroke | Change to the opposite tool | – | – |
| Eyedropper | – | Set the background color | – | – |
| Marquee, lasso, magic wand, drag from inside the selection | Keep one axis | – | – | – |
| Move | Keep one axis | A copy moves | Select the layer below the pointer | – |
| Selection, brush, stamp, fill, eyedropper and similar tools | – | – | The Move tool for this drag | – |
| Free Transform | Change the option for the proportions. Rotation: steps of 15° | Keep the center | Distort. With Shift on a side: skew. With Shift and Alt on a corner: perspective | Confirm |
| Zoom | – | Zoom out | – | – |
| Hand | – | – | – | Fit on the screen |

The wheel zooms at the pointer. A turn away from you makes the picture larger. Shift and the wheel move the view to the side.
With the option *The wheel moves the view* in the preferences, the wheel moves the view up and down. Ctrl, Cmd or Alt and the
wheel always zoom. On a touchpad, two fingers move the view, and a pinch zooms.

## 8. How to add a part

### A scroll area

Make a scroll area with `col()`, and give it a height. In an `el()` or a `row()`, the content gets the height of the area, and
then nothing can scroll. A handler for the wheel gets `precise` for a touchpad, which sends many small movements.

### A panel

1. Make `rune-app/src/panels/name.rs` with `State` (with `Default`), `view(ui: &Ui) -> El` and `header(ui: &Ui) -> Option<El>`.
2. Add one line to the table `panels!` in `panels/mod.rs`: name, module, title, icon, and `true` for the lower end of the rail.
3. The state is `st.panels.name`. The width of the content is `panels::W`.

### A dialog

1. Make `rune-app/src/dialogs/name.rs` with a type that implements `Dialog`, and a function `open(st: &mut AppState)`.
2. Add `pub mod name;` to `dialogs/mod.rs`.
3. Add a line to `open_for` for a command of the engine, or to `open_action` for a `ui_action` of the engine.
4. Use `st.with_dialog::<Name>(|d, st| ..)` in the handlers. The dialog is not in the state during this call.
5. A text field needs a place that always exists. Put its `TextEdit` into the state of a panel, not into the dialog.

### A tool

1. Add a line to the table `tools!` in `tools/catalog.rs`: identifier, name, key, icon, cursor and help text, in its group.
2. A new group also needs a line in `families!` in `tools/mod.rs`, and a module with `State`, `input`, `options`, `overlay`,
   `confirm` and `cancel`.

### A scene

A scene is a named state of the window for screenshots and tests. Its type is `scenes::Scene`: a name and a
`fn(&mut AppState)`.

1. Add `pub fn scenes() -> Vec<crate::scenes::Scene>` to the module of the panel or the dialog.
2. Add the call to `scenes()` in `panels/mod.rs` or `dialogs/mod.rs`.

### Screenshots

Run these commands from the root of the repository. They need no window, no GPU and no network.

```sh
cargo build --offline --manifest-path tools/ui-harness/Cargo.toml
B=tools/ui-harness/target/debug/ui-harness
$B list
$B render actions --out out --scale 2
$B render all --out out --size 1440x900 --scale 1
cargo test --offline --manifest-path tools/ui-harness/Cargo.toml --workspace
```

`tools/ui-harness/README.md` describes how a test sends pointer and key events.

## 9. Motion, time and long work

### Where these parts are

| Part | Where |
| --- | --- |
| Playback clock | `AppState::poll`, `panels/timeline.rs` |
| Background jobs | `jobs.rs`. Batch, the export of the timeline and the exact picture of a filter use it |
| Fast picture while a slider moves | `preview.rs`, and `studio5/filters/quick.rs` in the engine |
| Windows of the system for Open, Save and folders | `AppState::pick_file`, `dialogs/path.rs` |
| Motion | `ui/motion.rs` |
| Canvas on the graphics processor | `render.rs`, `shell/stage.rs` |
| Colors of the monitor | `display.rs` |
| Control from another program | `control.rs` |
| Web page | `web.rs`. **Not compiled yet** |

### Motion

| Moment | Value |
| --- | --- |
| Button while the pointer is down | Scale 0.97 |
| Popover, dialog or message that comes or goes | 160 to 200 ms |
| Curve | Strong ease-out: a fast start and a slow end |
| Action from a key, also from the command search | No motion |
| The system asks for reduced motion | No scale and no movement. The end state shows at once |

- Motion never delays an operation. The new state of the program is valid at the start of the motion.
- The picture, the overlays of tools, sliders and number fields follow the pointer directly. They have no motion.
- Use the shared values. Do not write a duration or a curve in a panel or a dialog.

### Playback clock

`AppState::poll(now, tx)` runs at the start of a frame. `now` is the clock of the framework in seconds. The timeline calculates
the time of the playback from the difference between `now` and the start. Thus a slow frame skips pictures, and the playback
keeps its speed. `tx.wake_after(time)` asks for the next frame. Ask only when something changes: a picture of the timeline, the
end of a message, or a job. The window does not draw when nothing changes.

### Live preview of a slider

`preview.rs` shows a fast picture above the document while a slider moves, and a job calculates the exact picture after a
pause. These rules keep the stage correct:

- A result of a job counts only if its token is still the newest one. Cancel, another tab and a new value change the token.
- The copy for a job gets the settings of the view from `same_view`: channels, soft proof, gamut warning and exposure.
- The panels and Undo work while the window is open. After each other `touch`, the pictures go away, and the newest values
  get a new exact picture.
- When the command reports an error, the stage shows the document, and the next value uses the normal preview.

### Background jobs

Work that can take longer than one second runs beside the window.

1. Read all input in the thread of the window. The work must own its data. `jobs::copy` gives a copy of the document.
2. Start it with `jobs::start` (the result is a message) or `jobs::start_with` (a function of the window gets the result).
3. Call `progress.step(done, total)` after each part. The result `false` means that the person pressed Cancel.
4. The status bar shows the name, the progress and Cancel. A window can show more.
5. Cancel stops the work after the part that runs now. Files that are complete stay.
6. In tests and scenes the work is complete when `start` returns.

Batch is the example for a window. It shows the file that runs now, the number of complete files and the number of errors.
**Cancel batch** stops the work and shows the list. **Hide window** lets the work go on, and the menu command opens the window
again. At the end, the window lists each file with its new name or its error.

### Files

`st.pick_file(|st, path| ..)` and then `st.flush(tx)` open the window of the system for one file. `dialogs/path.rs` is the
window of the program for a place and a name. All file operations go through the file limits of the session.

## 10. Limits

- **The tests use a test double of the framework.** It is in `tools/ui-harness/rune` and `tools/ui-harness/rune-kit`. The
  pictures of the double and of the real Rune are almost equal. The page
  [UI test harness](studio5/ui-harness.md#checks) has the comparison.
- **Motion has no test.** The double has no clock. It draws only the end state.
- **Pen data is not proven.** The program has no proven function for the pressure or the tilt of a pen.
- **A field for a folder accepts text.** Its button takes the folder of a file that the person selects.
- **One batch at a time.** The Batch window shows the batch that runs until it ends or until the person cancels it.
- **The export of layer comps and data sets waits.** These two windows still run in the thread of the window.
