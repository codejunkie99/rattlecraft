#!/bin/sh
# A sample plug-in for RattleCraft: each channel becomes 0 or 255.
set -eu
LC_ALL=C
export LC_ALL

number() { printf '%s\n' "$line" | sed -n "s/.*\"$1\":\([0-9][0-9]*\).*/\1/p"; }

IFS= read -r line
if [ "$(number api)" != 1 ]; then
    printf '{"type":"error","message":"This plug-in needs version 1 of the protocol."}\n'
    exit 1
fi
printf '{"type":"hello","api":1,"name":"Threshold"}\n'

IFS= read -r line
bytes=$(number bytes)
printf '{"type":"result","width":%s,"height":%s,"bytes":%s}\n' "$(number width)" "$(number height)" "$bytes"
head -c "$bytes" | tr '\000-\177\200-\377' '[\000*128][\377*128]'
