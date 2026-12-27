#!/bin/bash
# where does the reader stand when it hangs? closed at once, nothing written
cd "$(dirname "$0")" || exit 1
cc -O2 -Wall -o p3 fifo_probe3.c || exit 1
D=$(mktemp -d "${TMPDIR:-/tmp}/fifo-probe.XXXXXX")
for w in 1 2 3; do ./p3 4000 0 -1 "$D" cat @ & done; wait
for w in 1 2 3; do ./p3 20000 0 -1 "$D" self & done; wait
rmdir "$D"
