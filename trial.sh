#!/bin/bash
# Trial, never merged: old and new test in turn, quiet and busy, then the new one with the fault of #3555 put back.
set -u
B=$(CARGO_TERM_COLOR=never cargo test -p videorc-backend --bin videorc-backend --no-run 2>&1 | tee /dev/stderr | sed -n 's/.*Executable unittests.*(\(.*\))$/\1/p' | tail -1)
[ -x "$B" ] || { echo "no test program"; exit 9; }
M=session_audio::mix_tests; N=a_short_pause_of_the_output_loses_no_sound; O=trial_old_short_pause; bad=0
one() { local label=$1 test=$2 out c; shift 2
  out=$(env "$@" "$B" --exact "$M::$test" --nocapture 2>&1); c=$?
  echo "$out" | grep -q "running 1 test" || { echo "$label: test not found"; exit 9; }
  echo "$label exit=$c $(echo "$out" | grep -E '^attempt|Screen, |left:|showed nothing|ended by itself|only [0-9]+ read' | tr '\n' ';')"; return $c; }
round() { for i in 1 2 3 4 5 6 7 8; do one "$1 $i old" $O W_SLEEP=1; one "$1 $i new" $N A=1 || bad=1; done; }
echo "== quiet"; round quiet
echo "== busy"; P=(); for i in $(seq $(( $(sysctl -n hw.ncpu) * 2 ))); do (while :; do :; done) & P+=($!); done
round busy; kill "${P[@]}"; wait 2>/dev/null
echo "== fault, must fail"; for i in 1 2 3; do one "fault $i new" $N W_FAULT=1 && { echo "NOT CAUGHT"; bad=1; }; done
echo "== end, bad=$bad"; exit $bad
