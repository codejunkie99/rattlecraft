#!/usr/bin/env bash
# Makes a disk image (a DMG file) from a Mac application. It runs only on macOS.
#
#   tools/make-dmg.sh dist/RattleCraft.app dist/RattleCraft.dmg
#
# `rune bundle --format dmg` calls hdiutil without a size. The volume is then too small for the program, and hdiutil
# stops with "No space left on device". This script calculates the size from the files.
set -euo pipefail

if [ $# -ne 2 ] || [ ! -d "$1/Contents" ]; then
  echo "usage: tools/make-dmg.sh NAME.app NAME.dmg" >&2
  exit 2
fi
app=${1%/}
dmg=$2

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
# A person installs the program with a drag to the folder Applications.
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"

# The file system needs space too. The DMG file is compressed, so empty space does not make it larger.
bytes=$(find "$app" -type f -exec cat {} + | wc -c)
size=$((bytes / 1048576 * 3 / 2 + 64))

# On the computers of GitHub, another program can use the new volume for a moment. Then hdiutil says "Resource busy".
attempt=1
until hdiutil create -volname "$(basename "$app" .app)" -srcfolder "$stage" -size "${size}m" -format UDZO -ov "$dmg"; do
  if [ "$attempt" -ge 3 ]; then
    echo "error: hdiutil failed $attempt times for a volume of $size MB. Free space of the disk:" >&2
    df -h "$(dirname "$dmg")" >&2
    exit 1
  fi
  attempt=$((attempt + 1))
  sleep 5
done
hdiutil verify "$dmg"
