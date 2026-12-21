#!/bin/bash
# Incremental Stage-0 Rattle compiler wrapper for RattleCraft.
# Preserves cached core/global/alloc/bump stages in $WORK and recompiles only user crates
# listed after `bump` in crates.txt.
#
# Usage:
#   ./tools/rattle-stage0-build.sh <crates.txt> <output-elf>

set -euo pipefail

if [ $# -lt 2 ]; then
  echo "Usage: $0 <crates.txt> <output-elf>" >&2
  exit 2
fi

CRATES=$(realpath "$1")
OUTPUT=$(realpath -m "$2")

export PATH="/home/antigravity/rattle-upstream/antt/target/release:$PATH"
export ANTT="/home/antigravity/rattle-upstream/antt/target/release/antt"
export ANTT_CACHE_DIR="${ANTT_CACHE_DIR:-/home/antigravity/rattle-stage0-cache/antt-cache}"
export WORK="${WORK:-/home/antigravity/rattle-stage0-cache/work}"
export JOBS="${JOBS:-4}"
export JOB_MEMORY="${JOB_MEMORY:-3}"

mkdir -p "$WORK" "$ANTT_CACHE_DIR" "$(dirname "$OUTPUT")"

# Detect start item ID of the first non-base crate dynamically if cached.
BASE_END_ID="${BASE_END_ID:-}"
if [ -z "$BASE_END_ID" ] && [ -d "$WORK" ]; then
  for first_user in os geom model; do
    if [ -f "$WORK/Crate_${first_user}" ]; then
      parsed_id=$(head -c 200 "$WORK/Crate_${first_user}" | sed -En '1s/^[^=]*= \[\]; count = ([0-9]+).*/\1/p')
      if [ -n "$parsed_id" ]; then
        BASE_END_ID="$parsed_id"
        break
      fi
    fi
  done
fi
BASE_END_ID="${BASE_END_ID:-19030}"

if [ -d "$WORK/src" ]; then
  cd "$WORK"
  base_re='^(core|global|alloc|bump)$'
  user_crates=()
  while read -r cname _rest || [ -n "${cname:-}" ]; do
    [ -z "$cname" ] && continue
    [[ "$cname" =~ $base_re ]] && continue
    user_crates+=("$cname")
  done < "$CRATES"

  for f in Crate_*; do
    [ -e "$f" ] || continue
    cname="${f#Crate_}"
    [[ "$cname" =~ $base_re ]] && continue
    user_crates+=("$cname")
  done

  if [ ${#user_crates[@]} -gt 0 ]; then
    mapfile -t uniq_crates < <(printf '%s\n' "${user_crates[@]}" | sort -u)
    for cname in "${uniq_crates[@]}"; do
      rm -f "Syntax"*"_${cname}" "Syntax"*"_${cname}".* \
            "Part"*"_${cname}" "Part"*"_${cname}".* \
            "Imported_${cname}" "Imported_${cname}".* \
            "Crate_${cname}" "Crate_${cname}".* \
            "Seen_${cname}" "Seen_${cname}".* \
            "src/Syntax"*"_${cname}.antt" "src/StepSyntax"*"_${cname}.antt" \
            "src/Part"*"_${cname}.antt" "src/StepPart"*"_${cname}.antt" \
            "src/Imported_${cname}.antt" "src/StepImported_${cname}.antt" \
            "src/Crate_${cname}.antt" "src/StepCrate_${cname}.antt" \
            "src/Seen_${cname}.antt" \
            "pieces/${cname}."*
      sed -i -E "/^pub mod (Step)?(Syntax[0-9]+|Part[0-9]+|Imported|Crate|Seen)_${cname}\$/d" src/Lib.antt
    done
  fi

  for f in Mir[0-9]*; do
    [ -e "$f" ] || continue
    [[ "$f" == *.* ]] && continue
    id="${f#Mir}"
    if [ "$id" -ge "$BASE_END_ID" ]; then
      rm -f "Mir${id}" "Mir${id}".* "src/Mir${id}.antt" "src/StepMir${id}.antt"
      sed -i -E "/^pub mod (Step)?Mir${id}\$/d" src/Lib.antt
    fi
  done

  rm -f Every Every.* Ends Ends.* BuiltIn BuiltIn.* Definers Definers.* \
        Main Main.* Whole Whole.* Layout Layout.* Statics Statics.* \
        Count Count.* Uncompiled Uncompiled.* Piece* Survey* Entries* \
        stubs statics skipped skipped.paths uncompiled items seen new calls again errors _* \
        src/Every.antt src/StepEnds.antt src/BuiltIn.antt src/StepBuiltIn.antt \
        src/Definers.antt src/StepDefiners.antt src/StepMain.antt src/Whole.antt \
        src/Layout.antt src/Statics.antt src/Target.antt src/Compiled.antt \
        src/StepCount.antt src/StepUncompiled.antt src/StepPiece* src/StepSurvey* src/Entries*
  sed -i -E '/^pub mod (Every|StepEnds|BuiltIn|StepBuiltIn|Definers|StepDefiners|StepMain|Whole|Layout|Statics|Target|Compiled|StepCount|StepUncompiled|StepPiece|StepSurvey|Entries)/d' src/Lib.antt
fi

exec /home/antigravity/rattle-upstream/rattle/reference/stage0/stage0.sh --unproved "$CRATES" "$OUTPUT"
