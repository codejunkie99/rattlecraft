# Packages

This page shows how to make programs from the source. The CI workflow does these steps on Linux, macOS and Windows.

## Command-line program and MCP server

```bash
cargo build --release --locked --manifest-path rust-engine/Cargo.toml
```

The result is one file: `rust-engine/target/release/rattlecraft-cli`, with the suffix `.exe` on
Windows. It contains the fonts. The source has no code for only one system, except for the print
commands. The page [print](studio5/print.md) describes the printers.

## Window

`rune-app/Cargo.toml` uses the path `../../rune-upstream`. Rune must be a checkout with the name
`rune-upstream` next to this repository. You need access to the repository `anomalyco/rune`. Rune
names its Rust version in `rust-toolchain.toml`. An older version cannot read its manifest.

```bash
git clone https://github.com/anomalyco/rune.git ../rune-upstream
git -C ../rune-upstream checkout 22b484a2f18bfcabee83166f44f3e084381db019
rustup toolchain install 1.99.1
cargo +1.99.1 build --release --manifest-path rune-app/Cargo.toml
```

The result is `rune-app/target/release/RattleCraft`. The CI workflow installs these packages on Ubuntu before the
build: `libxcb1-dev libxkbcommon-dev libvulkan-dev libwayland-dev libdbus-1-dev`.

### Application packages

Rune has the command `rune bundle` for packages. Its settings are in `rune-app/Cargo.toml`: the name, the icon
`rune-app/assets/icon.png` and the file types. A Mac uses the same icon as an ICNS file. The command also builds the program. Run it in the folder of this
repository, on the system of the package.

macOS, `RattleCraft.app`, a ZIP file and a DMG file:

```bash
cargo +1.99.1 run --release --manifest-path ../rune-upstream/Cargo.toml -p rune-cli --bin rune -- bundle --manifest-path rune-app/Cargo.toml --out-dir dist --format app,app-zip --icon rune-app/assets/icon.icns --category public.app-category.photography --sign-identity -
tools/make-dmg.sh dist/RattleCraft.app dist/RattleCraft.dmg
```

The script gives `hdiutil` the size of the volume. The format `dmg` of `rune bundle` gives no size, and then the volume is too
small for the program. The DMG file has a link to the folder Applications, so a drag installs the program.

`--sign-identity -` makes a signature without a certificate. This is sufficient for your own computer. On a different
computer, macOS shows a warning. A package for other persons needs a Developer ID certificate and `--notarize`.

Linux, a `.tar.gz` file and a `.deb` file:

```bash
cargo +1.99.1 run --release --manifest-path ../rune-upstream/Cargo.toml -p rune-cli --bin rune -- bundle --manifest-path rune-app/Cargo.toml --out-dir dist --format tar-gz,deb --category Graphics
```

Windows, a ZIP file:

```bash
cargo +1.99.1 run --release --manifest-path ../rune-upstream/Cargo.toml -p rune-cli --bin rune -- bundle --manifest-path rune-app/Cargo.toml --out-dir dist --format win-zip
```

After a double click on a file, macOS gives the file to the program, and the window opens it in a new tab. Linux and
Windows give the file on the command line.

On Linux x86-64, the command made all these packages except the DMG file. It used the settings of this repository and a
program for Linux. This checked the contents of `Info.plist`, the file types and the menu entry of Linux. Nobody started
a package on a Mac or on a Windows computer with a display.

## Small program for Linux (`bin/rattle-craft`)

`tools/rattle-stage0-build.sh crates.txt bin/rattle-craft` builds this program from `crates/`. It
runs only on Linux x86-64, because `crates/os` uses the system calls of this system. The script needs
a checkout of Rattle with a release build of `antt`. The default folder is `rattle-upstream` next to
this repository. The variable `RATTLE_UPSTREAM` selects a different folder, and
`RATTLE_STAGE0_CACHE` selects the cache folder.

The file in the repository comes from the earlier version. It does not contain the areas in
`rust-engine/src/studio5/`. For normal work, use the window or `rattlecraft-cli`.

## Continuous integration

`.github/workflows/ci.yml` has these jobs for Linux and Windows:

| Job | Contents |
| --- | --- |
| Repository checks | Paths, crate lists, `rt_core`, theorems with numbers, scripts, format |
| Engine, CLI and MCP | Build, tests and a program file for Linux and Windows |
| Window with the test double | The tests of the window without Rune |
| Rune GPU UI | The window with Rune on Linux and Windows, its tests and the packages. The workflow file has the tested revision of Rune in `RUNE_REF`. A repository variable with this name selects another revision |
| Web page | The web page, and its start in Chrome |

`.github/workflows/macos.yml` has one job for macOS: the window with Rune, its tests, the packages, the tests of the engine and
the command-line program. GitHub has few Macs, and it cancels a job that waits for more than 15 minutes. To start only this
workflow again, add the label `macos` to the pull request, or use the button *Run workflow* on the page of the workflow. The button
is there after the file is on `main`.

The workflows run for each pull request and for each change on `main`. The packages, the programs and the web page are artifacts of
the run.
