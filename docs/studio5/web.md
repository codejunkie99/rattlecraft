# Web page (WebAssembly)

RattleCraft can also be a web page. The engine and the window are the same code. Only the module
`rune-app/src/platform.rs` and two small modules of the engine are different for the browser.

**Status:** the CI job `web` builds the page and starts it in Chrome. On 22 December 2026 a script also used the page in
Chromium without a window and without a graphics processor. It opened the sample and a Photoshop file with three layers, painted
a stroke, used Undo, opened a menu, the search, a filter, the panels and the preferences, and exported a PNG file. The console of
the browser had no error. Nobody used the page in Firefox or Safari.

## Build

    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version "$(tools/build-web.sh --wasm-bindgen-version)" --locked
    tools/build-web.sh

`tools/build-web.sh` installs nothing. If a tool is missing, it prints the command. It needs the source of Rune in the
folder `rune-upstream` next to this repository, and it calls `scripts/web-build.sh` of Rune. The result is in `dist/web`.
Send the complete folder with HTTPS, or use `localhost`. The type of the `.wasm` file must be `application/wasm`.

`python3 tools/check_web.py` starts the page in Chrome or Chromium without a window, and it checks the picture of the start page.

The CI job `web` does the same steps. It uses the revision of Rune in `RUNE_REF`, and it keeps the page as the artifact
`rattlecraft-web`.

## What is different in the browser

| Function | In the browser |
| --- | --- |
| Open | The file window of the browser. The page keeps the file in its memory |
| Save, export | The page keeps the file in its folder `Downloads`, and the browser downloads it. Each Save is a new download |
| Close | The browser asks before it closes a page with changes |
| Settings | In `localStorage` with the name `rattlecraft.settings` |
| Recent files, installed plug-ins | They go away with the page |
| Recovery copies | None. The memory goes away with the page |
| Threads | One. Long commands stop the window until they end |
| Printers | Not available. Save a PDF file |
| ffmpeg, plug-ins that are programs | Not available. Export AVI, MOV or Y4M |
| Weights of neural networks | Pick the file. All files together have a limit of 1 GiB |

## Parts

- `rust-engine/src/studio5/clock.rs`: clock, process number and standard folders. The functions of the standard library
  stop the program in the browser. The window gives the clock of the browser to the engine, so the engine has no new crate.
- `rust-engine/src/studio5/memory_files.rs`: the files in the memory. `IoPolicy` uses them in the browser. So each
  command that reads or writes a file works without a change.
- `rune-app/src/platform.rs`: the file window, downloads, settings and work in the background.
- `rune-app/src/lib.rs`: the function `start`. The browser calls it, and `main.rs` calls it on the desktop.
- `rune-app/Cargo.toml`: the browser gets a list of features without `jspi`, so the page is not only for Chromium.
