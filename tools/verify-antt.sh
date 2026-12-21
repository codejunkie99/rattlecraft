#!/bin/bash
# Check the proofs in verification/ with AnTT. The exit code is not 0 if a proof is rejected or if a
# suite uses an axiom.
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

# Each suite is one value that uses its theorems. antt-core checks the value and all that it uses.
SUITES=(
  rattlecraft.All.rattlecraft_verified_suite
  rattlecraft.Complete.rattlecraft_remaining_suite
  rattlecraft.StudioV5.studio_v5_suite
)
status=0
for suite in "${SUITES[@]}"; do
  if ! "$ANTT_CORE" --kernel both --allow-native-ext nat --show "$suite" "$TMP/cache" > "$TMP/report" 2>&1; then
    cat "$TMP/report" >&2
    echo "$suite: antt-core rejects it"
    status=1
    continue
  fi
  items=$(sed -n 's/^-- it rests on \([0-9]*\) other items.*/\1/p' "$TMP/report")
  axioms=$(sed -n 's/^-- it rests on .*axioms: \(.*\)$/\1/p' "$TMP/report")
  echo "$suite: rests on ${items:-unknown} items; axioms: ${axioms:-unknown}"
  if [ "$axioms" != none ] || [ "$(tail -n 1 "$TMP/report")" != passed ]; then
    status=1
  fi
done
if [ "$status" -ne 0 ]; then
  echo failed
  exit 1
fi
echo passed
