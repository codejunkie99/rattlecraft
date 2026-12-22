#!/usr/bin/env bash
# Builds the web page of RattleCraft into dist/web. The script installs nothing. If a tool is missing, it prints the
# command that installs it.
#
#   tools/build-web.sh                          build the page
#   tools/build-web.sh --dev                    all options go to the build script of Rune
#   tools/build-web.sh --wasm-bindgen-version   print the version of wasm-bindgen that the lock file needs
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
app="$root/rune-app"
rune="$root/../rune-upstream"
target=wasm32-unknown-unknown

# The tool must have the same version as the crate.
version=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/[^0-9.]/, ""); print; exit }' "$app/Cargo.lock")
if [ "${1:-}" = --wasm-bindgen-version ]; then
  echo "$version"
  exit 0
fi

missing=0
if [ ! -d "$(rustc --print sysroot)/lib/rustlib/$target/lib" ]; then
  echo "The Rust target is missing. Install it: rustup target add $target" >&2
  missing=1
fi
if [ "$(wasm-bindgen --version 2>/dev/null || true)" != "wasm-bindgen $version" ]; then
  echo "wasm-bindgen $version is missing. Install it: cargo install wasm-bindgen-cli --version $version --locked" >&2
  missing=1
fi
if [ ! -f "$rune/scripts/web-build.sh" ]; then
  echo "The source of Rune is missing. Put it into the folder rune-upstream next to this repository." >&2
  missing=1
fi
[ "$missing" = 0 ] || exit 1

# The script of Rune makes a small program by default. The pixel loops of the engine need a fast one. The vector instructions
# work in Chrome 91, Firefox 89, Safari 16.4 and all later versions.
export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-3}"
export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+simd128"

mkdir -p "$root/dist/web"
cd "$app"
"$rune/scripts/web-build.sh" rattlecraft-app --out "$root/dist/web" "$@"
echo "The page is in dist/web. To see it: python3 -m http.server --directory dist/web 8080"
