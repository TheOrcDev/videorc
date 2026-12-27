#!/bin/bash
# two.sh stop|short : "stop" = close after half a second of sound (a normal Stop), no cure; "short" = 0 or 1 piece, without and with a cure
cd "$(dirname "$0")" || exit 1
cc -O2 -Wall -o p2 fifo_probe2.c || exit 1
D=$(mktemp -d "${TMPDIR:-/tmp}/fifo-probe.XXXXXX"); F=$(command -v ffmpeg)
three() { local r=$1 c=$2 u=$3; for w in 1 2 3; do ./p2 "$r" "$c" "$u" "$D" cat @ & done; wait
  for w in 1 2 3; do ./p2 "$r" "$c" "$u" "$D" "$F" -v error -f f32le -ar 48000 -ac 2 -i @ -f null - & done; wait; }
case $1 in
  stop) three 3000 50 -1 ;;
  short) for c in 0 1; do for u in -1 0 5; do three 1200 $c $u; done; done; three 400 50 0; three 400 50 5 ;;
esac
rmdir "$D"
