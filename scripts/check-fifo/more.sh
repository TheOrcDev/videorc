#!/bin/bash
# only the case that hung: the writer closes at once and wrote nothing
cd "$(dirname "$0")" || exit 1
cc -O2 -Wall -o fifo_probe fifo_probe.c || exit 1
D=$(mktemp -d "${TMPDIR:-/tmp}/fifo-probe.XXXXXX"); F=$(command -v ffmpeg)
for w in 1 2 3; do ./fifo_probe 2500 0 "$D" cat @ & done; wait
for w in 1 2 3; do ./fifo_probe 2500 0 "$D" "$F" -v error -f f32le -ar 48000 -ac 2 -i @ -f null - & done; wait
rmdir "$D"
