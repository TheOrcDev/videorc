#!/bin/bash
# Mac or Linux, about one to two minutes. Needs cc; ffmpeg if there is one. Opens no camera, microphone or screen.
cd "$(dirname "$0")" || exit 1
cc -O2 -Wall -o fifo_probe fifo_probe.c || exit 1
D=$(mktemp -d "${TMPDIR:-/tmp}/fifo-probe.XXXXXX"); N=${1:-400}
for hold in 0 1 20; do for w in 1 2 3; do ./fifo_probe "$N" $hold "$D" cat @ & done; wait; done
F=$(command -v ffmpeg) && for hold in 0 20; do for w in 1 2 3; do ./fifo_probe 60 $hold "$D" "$F" -v error -f f32le -ar 48000 -ac 2 -i @ -f null - & done; wait; done
rmdir "$D"
