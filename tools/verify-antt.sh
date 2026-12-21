#!/bin/bash
# Check the proofs in verification/ with AnTT.
#
# Usage:
#   ./tools/verify-antt.sh
#
# Variables:
#   RATTLE_UPSTREAM  checkout of Rattle (default: rattle-upstream next to this repository)
#   ANTT             the antt program (default: the release build in RATTLE_UPSTREAM)
#   ANTT_CORE        the antt-core program (default: next to ANTT)

set -euo pipefail

fail() {
  echo "error: $*" >&2
  exit 1
}

REPOSITORY=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
UPSTREAM="${RATTLE_UPSTREAM:-$REPOSITORY/../rattle-upstream}"
[ -d "$UPSTREAM" ] || fail "no Rattle checkout in $UPSTREAM. Set RATTLE_UPSTREAM"
UPSTREAM=$(cd "$UPSTREAM" && pwd)
ANTT="${ANTT:-$UPSTREAM/antt/target/release/antt}"
ANTT_CORE="${ANTT_CORE:-$(dirname "$ANTT")/antt-core}"
for program in "$ANTT" "$ANTT_CORE"; do
  [ -x "$program" ] || fail "$program does not exist. Build it in $UPSTREAM/antt, or set ANTT and ANTT_CORE"
done
[ -d "$UPSTREAM/antt/lib/native" ] || fail "no AnTT library in $UPSTREAM/antt/lib"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
mkdir "$TMP/project" "$TMP/cache"
cp -R "$REPOSITORY/verification/src" "$TMP/project/src"
# The project file has paths for the default folder. This copy uses RATTLE_UPSTREAM.
sed "s|\"[./]*/rattle-upstream/|\"$UPSTREAM/|" "$REPOSITORY/verification/antt-project.json" > "$TMP/project/antt-project.json"

XDG_CACHE_HOME="$TMP/cache" ANTT_CACHE_DIR="$TMP/cache" "$ANTT" check "$TMP/project"
"$ANTT_CORE" --kernel both --allow-native-ext nat --show rattlecraft.All.rattlecraft_verified_suite "$TMP/cache"
