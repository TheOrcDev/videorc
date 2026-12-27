#!/bin/bash
# the close right after the last piece (as the app does it) against 5 ms later; small batches in turn, so both see the same load
cd "$(dirname "$0")" || exit 1
cc -O2 -Wall -o p4 fifo_probe4.c || exit 1
D=$(mktemp -d "${TMPDIR:-/tmp}/fifo-probe.XXXXXX"); F=$(command -v ffmpeg)
three() { local r=$1 g=$2; shift 2; for w in 1 2 3; do ./p4 "$r" 3 "$g" -1 "$D" "$@" & done; wait; }
ff=("$F" -v error -f f32le -ar 48000 -ac 2 -i @ -f null -)
for i in 1 2 3 4 5; do
  [ $SECONDS -lt 2400 ] || { echo "stopped after $((i-1)) of 5 turns"; break; }
  three 500 0 "${ff[@]}"; three 1700 0 self; three 500 0 cat @
  three 250 5000 "${ff[@]}"; three 850 5000 self; three 250 5000 cat @
  echo "turn $i done after $SECONDS s"
done
rmdir "$D"
