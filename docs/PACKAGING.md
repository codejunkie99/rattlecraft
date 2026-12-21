# Packages

This page shows how to make programs from the source. The work on this version ran on Linux x86-64.
Nobody tested the steps for macOS and Windows.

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

The result is `rune-app/target/release/RattleCraft`. The program compiles with the source of
Rune. No release package was made for this version. The CI workflow installs these packages on Ubuntu before the build:
`libxcb1-dev libxkbcommon-dev libvulkan-dev libwayland-dev libdbus-1-dev`.

### Application for macOS

```bash
mkdir -p dist/RattleCraft.app/Contents/MacOS dist/RattleCraft.app/Contents/Resources
cp rune-app/target/release/RattleCraft dist/RattleCraft.app/Contents/MacOS/RattleCraft
# Add Contents/Info.plist with CFBundleIdentifier=dev.rattlecraft.studio, then:
hdiutil create -volname RattleCraft -srcfolder dist/RattleCraft.app -ov -format UDZO dist/RattleCraft.dmg
```

These steps do not sign the application. macOS shows a warning for an application without a
signature.

## Small program for Linux (`bin/rattle-craft`)

`tools/rattle-stage0-build.sh crates.txt bin/rattle-craft` builds this program from `crates/`. It
runs only on Linux x86-64, because `crates/os` uses the system calls of this system. The script needs
a checkout of Rattle with a release build of `antt`. The default folder is `rattle-upstream` next to
this repository. The variable `RATTLE_UPSTREAM` selects a different folder, and
`RATTLE_STAGE0_CACHE` selects the cache folder.

The file in the repository comes from the earlier version. It does not contain the areas in
`rust-engine/src/studio5/`. For normal work, use the window or `rattlecraft-cli`.

## Continuous integration

`.github/workflows/ci.yml` has these jobs:

| Job | Contents |
| --- | --- |
| Repository checks | Paths, crate lists, `rt_core`, theorems with numbers, scripts, format |
| Engine, CLI and MCP | Build, tests and a program file for Linux, macOS and Windows |
| Window with the test double | The tests of the window without Rune |
| Rune GPU UI | The window with Rune. It runs only if the repository variable `RUNE_REF` has a revision of Rune |

This version of the workflow did not run yet.
