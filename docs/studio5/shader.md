# Shader language and plug-ins

## Purpose

This area runs small programs that change or make images. It has these parts:

- a typed language for image filters, with a compiler that finds many errors in one run
- a machine that runs a program for 64 pixels at a time, on all processor cores
- presets: 26 example shaders in `examples/plugins/`, and the presets of the user
- plug-in packages (`.rcplugin`) with shaders, panels, or other programs
- functions for a text editor.

## Commands

All commands are in the Filter menu. `params` and `textures` take a JSON object, or a text with a JSON object.

| Id | Parameters (range, default) | Result |
| --- | --- | --- |
| `filter.shaderPluginRun` | `code` (the last shader), `params` ({}), `time` (-1000000 to 1000000, 0), `seed` (0 to 2147483647, 0), `textures` ({}) | `width`, `height`, `layer`, `newLayer`, `passes`, `parameters`, `warnings`, `legacy` |
| `shader.check` | `code` (the last shader) | `ok`, `errors`, `warnings`, `diagnostics`, `parameters`, `textures`, `passes`, `legacy` |
| `shader.presets.list` | none | `presets`, `count`, `saved` |
| `shader.presets.load` | `name` | `name`, `code`, `params`, `parameters` |
| `shader.presets.run` | `name`, `params`, `time`, `seed`, `textures` | the same as `filter.shaderPluginRun` |
| `shader.presets.save` | `name`, `code` (the last shader), `params`, `replace` (false) | `name`, `replaced`, `saved` |
| `shader.presets.delete` | `name` | `name`, `saved` |
| `shader.presets.export` | `path` (`shader-presets.json` in the output directory) | `path`, `count`, `bytes` |
| `shader.presets.import` | `path`, `replace` (false) | `imported`, `saved` |
| `plugin.list` | none | `plugins`, `count`, `processesAllowed` |
| `plugin.info` | `id` | the manifest data, `files`, `parameters`, and `panel`, `command` or `passes` |
| `plugin.install` | `path`, `replace` (false) | the manifest data, `enabled`, `replacedVersion` |
| `plugin.export` | `id`, `path` | `path`, `bytes` |
| `plugin.pack` | `id`, `name`, `version` (1.0.0), `kind` (filter, adjustment, generator), `code`, `author`, `description`, `license`, `path` | `path`, `bytes` |
| `plugin.enable` | `id`, `allowProcess` (false) | `id`, `enabled` |
| `plugin.disable` | `id` | `id`, `enabled` |
| `plugin.remove` | `id` | `id`, `removed`, `count` |
| `plugin.run` | `id`, `params`, `time`, `seed`, `textures`, `timeoutMs` (100 to 600000, 30000), `path` (export scripts) | `width`, `height`, `newLayer`, `parameters`, or `path` and `bytes` |

A run changes the active layer. It obeys the locks and the selection, and it adds one undo step. If the active layer has no pixels, the program gets the complete image and the result is a new layer. An empty `code` means the last shader of the session. Programs of version 4 still run.

`diagnostics` is a list. Each item has `severity`, `code`, `message`, `hint`, `line`, `column`, `endLine`, `endColumn`, `start` and `end`. Lines and columns start at 1. `start` and `end` are positions in bytes.

## Language

A file has the ending `.rcsl`. This program makes a blur:

```glsl
// A soft blur in two passes.
param float radius = 6.0 [0, 150] px "Radius";
kernel gauss(int x)[ceil(radius)] normalized = exp(-4.5 * float(x * x) / max(radius * radius, 0.01));
pass horizontal { color = convolveX(gauss); }
pass vertical { color = convolveY(gauss); }
```

- **Types**: `float`, `int`, `bool`, `vec2`, `vec3`, `vec4`, `mat3`, and arrays with a fixed length. An `int` becomes a `float` automatically. The opposite change needs `int(x)`.
- **Statements**: variables, `if`, `else`, `for`, `while`, `break`, `continue`, `return`. A variable without a value is 0.
- **Functions** can have the same name with different parameters. A function cannot call itself.
- **Result**: `color` is the result of a pass. It starts as the pixel of the input image. `return` with a `vec4` or `vec3` is also possible.
- **Forms**: `pass name { … }`, statements without a pass, or `vec4 main() { … }`.
- **Pass options**: `edge = clamp`, `wrap`, `mirror` or `transparent`; `scale = 0.5` for a smaller image; `data` for values that are not colors.
- **Parameters**: `param float|int|bool|color|choice name = value [min, max] unit "Label";`. The units are `px`, `percent` and `deg`. A value in `px` follows the scale of a preview and of a pass.
- **Images**: `src(p)`, `srcNearest(p)`, `original(p)`, `tex(name, p)`, `texNearest(name, p)`, `fetch(name, x, y)`, `texSize(name)`. `name` is a texture or an earlier pass. A position is in pixels.
- **Textures**: `texture paper wrap "Paper";`. `textures` connects the name to a layer name, a layer id, `"composite"` or `{"path": "…"}`. Without an entry, the program uses the layer with the same name.
- **Kernels**: `kernel k = { 0, 1, 0; 1, 2, 1; 0, 1, 0 };` or a formula as in the example. `convolve`, `convolveX` and `convolveY` use them.
- **Inputs**: `coord`, `uv`, `size`, `time`, `seed`, `foreground`, `background`, `origin`, `pixelScale`.

An operation never gives NaN or infinity. A number divided by 0 is the largest number, and 0 divided by 0 is 0. An index that the compiler does not know is limited to the length of the array.

## Session state

`session.v5.shader` has `presets` and `plugins`. They belong to the application: a new document and undo do not change them. They stay until the program ends. The module `studio5::shader` has these functions for the user interface:

- `compile(text) -> Compiled`: `diagnostics`, `params`, `textures`, `passes`, `legacy`. It does not run the program, so it also gives the parameters for a dialog.
- `check_json(&Compiled)` and `param_json(&Param)`: the same data as JSON.
- `editor::highlight(text) -> Vec<Token>`: the classes for syntax colors.
- `editor::completions(text, at) -> Vec<Completion>`: the names that can complete a word.
- `editor::preview(session, &Compiled, &RunRequest, max_side)` and `editor::preview_text(…)`: a small result. The document does not change.
- `examples::EXAMPLES`: the built-in shaders with name, category and description.
- `plugins::list(session) -> &[Installed]`: the plug-ins with `plugin.params` (typed parameters) and `enabled`.
- `plugins::install(session, bytes, replace)`, `plugins::describe(&Installed)`, `plugins::pack_shader(…)`.

To show plug-ins in the Filter menu, read `plugins::list(session)` when the menu opens. Add one entry for each enabled plug-in with the kind filter, adjustment or generator. Make a dialog from `plugin.params`, and then call `plugin.run` with `id` and `params`.

## File formats

### Presets

A JSON file with `format` = `rattlecraft-shader-presets`, `version` = 1, and `presets`: a list of `name`, `code` and `params`.

### Package (`.rcplugin`)

A ZIP archive with `manifest.json` and other files. The sources of the samples are in `examples/plugins/packages/`.

| Key | Content |
| --- | --- |
| `id` | `author.plugin-name`: small letters, digits, `-` and `.` |
| `name`, `author`, `description`, `license` | texts; only `name` is necessary |
| `version`, `minAppVersion` | `1.2.3`; `minAppVersion` is optional |
| `api` | 1 |
| `kind` | `filter`, `adjustment`, `generator`, `exportScript` or `panel` |
| `runtime` | `shader` or `process`; a panel has none |
| `entry` | the file of the shader, or the JSON file of the panel |
| `command` | for `process`: the program and its arguments; `{package}` is the directory of the files |
| `parameters` | for `process`: a list of `name`, `label`, `type`, `min`, `max`, `default`, `options`, `unit` |
| `permissions` | `pixels`, `process` |
| `categories` | a list of texts |

A package has at most 32 MB, 256 files, and 64 MB when unpacked. The installation refuses unsafe names, two names that differ only in capital letters, unknown permissions, a shader with errors, and a panel with an unknown command. An equal or older version needs `replace`.

### Protocol for other programs

A plug-in with the runtime `process` starts a program with the rights of the user. This is only possible if the session has no limits for files, and if the user enabled the plug-in with `allowProcess`. The host uses no shell. The program gets only the variables `PATH`, `LC_ALL`, `PYTHONDONTWRITEBYTECODE` and `RATTLECRAFT_PLUGIN_API` (and `SystemRoot` on Windows).

Each message is one line of JSON. Pixels are RGBA with 8 bits for each channel, without padding.

1. Host: `{"type":"hello","api":1,"host":"RattleCraft","version":"…"}`
2. Plug-in: `{"type":"hello","api":1}`
3. Host: `{"type":"run","width":W,"height":H,"format":"rgba8","bytes":N,"kind":"…","params":{…},"time":0,"seed":0,"foreground":[…],"background":[…]}` and then N bytes
4. Plug-in, optional: `{"type":"progress","value":0.5}`
5. Plug-in: `{"type":"result","width":W,"height":H,"bytes":N}` and then N bytes, or `{"type":"error","message":"…"}`

An export script sends `{"type":"result","bytes":N,"extension":"txt"}` and then the bytes of the file. The host stops the program after the result, after an error, on cancel, and at the time limit. A line has at most 64 KB, a result has at most 1 GB, and a side has at most 30000 pixels.

## Checks

- The two sample programs (Python and shell) ran with an independent host in Python. The results were correct.
- `zipfile` of Python made the five sample packages and tested them.
- The Rust code and its tests were written before the first common compile. This page does not give test results for them.

## Performance

Not measured.

## Limits

- Installed plug-ins and saved presets are not on the disk. Export them to keep them.
- The machine works with the 8-bit pixels of a layer. It does not read the data of a deep layer.
- A plug-in with the runtime `process` is not in a sandbox. It can do everything that the user can do.
- The host stops only the program that it started, and not the programs that this program starts. It deletes its files, but the empty directory stays.
- A command cannot be cancelled from the user interface. The function `process::run` and the type `render::Inputs` have a `cancel` flag for this.
- A pass has at most 60000 nodes after expansion of functions. A loop has at most 4 million steps for a batch. The passes use at most 2 GB. A kernel has at most a radius of 512 with one axis, and 64 with two axes.
