#!/bin/bash
# w245-check.sh green|a|b ...: all app tests once and point tests 25 times per core set | red check a | red check b
set -uo pipefail; bad=0; X="--workspace --exclude videorc-backend --exclude videorc-native-preview-addon --exclude videorc-wer-helper"
bin(){ cargo test -p videorc-app --bin Videorc --no-run --message-format=json 2>/dev/null | jq -r 'select(.executable!=null and .profile.test==true)|.executable' | tail -1; }
U=a_second_click_undoes_the_first; S=an_on_sent_between_two_clicks_is_taken_back; L=an_on_that_lands_late_is_taken_back; I=a_backend_that_ignores_off_is_asked_with_a_pause; T=a_refused_on_can_be_taken_back; O=a_refused_off_is_handed_over_until_the_backend_has_it
green(){ echo "=== ALL APP TESTS"; cargo test $X --no-fail-fast 2>&1 | tee all.txt || bad=1
 for t in $U $S $L $I $T $O an_older_snapshot_never_undoes_a_newer_one; do grep -qE "^test .*$t \.\.\. ok" all.txt || { echo "MISSING OR RED $t"; bad=1; }; done
 B=$(bin); [ -x "$B" ] || { echo "NO TEST PROGRAM"; exit 1; }
 if command -v taskset >/dev/null; then sets="0 1,2"; else sets="-"; fi
 rm -rf rep; mkdir rep; for s in $sets; do ( n=0; for i in $(seq 25); do p=; [ "$s" = - ] || p="taskset -c $s"; (cd apps/videorc && $p "$B" point::) > rep/$s-$i.txt 2>&1 || { n=$((n+1)); echo "red $s $i"; grep -E 'panicked|^test .*FAILED' -A1 rep/$s-$i.txt; }; done; echo "$n" > rep/$s.bad; echo "REPEAT cores=$s: $n of 25 runs red" ) & done; wait
 for s in $sets; do [ "$(cat rep/$s.bad)" = 0 ] || bad=1; done; }
# red <a|b> <may be red> <must be red>...
red(){ k=$1 may=$2; shift 2; echo "=== RED CHECK $k"; git apply w245-red-$k.patch || { bad=1; return; }; find apps crates/videorc-app-core -name '*.rs' -exec touch {} +
 B=$(bin); [ -x "$B" ] || { echo "NO RED PROGRAM $k"; bad=1; git apply -R w245-red-$k.patch; return; }
 (cd apps/videorc && "$B" point::) > red-$k.txt 2>&1; grep -E '^test .*FAILED|^test result|panicked' -A1 red-$k.txt
 must=" $* "; for t in "$@"; do grep -qE "^test .*$t \.\.\. FAILED" red-$k.txt || { echo "NOT RED in $k: $t"; bad=1; }; done
 for t in $(grep -E '^test .*FAILED' red-$k.txt | sed -E 's/^test (.*::)?([a-z_]+) .*/\2/'); do case "$must$may " in *" $t "*) ;; *) echo "ALSO RED in $k: $t"; bad=1;; esac; done
 grep -q "the order wasn't forced" red-$k.txt && { echo "ORDER NOT FORCED in $k"; bad=1; }
 git apply -R w245-red-$k.patch; find apps crates/videorc-app-core -name '*.rs' -exec touch {} +; }
for w in "$@"; do case $w in green) green;; a) red a $O $U $S $L $I;; b) red b none $T $L $I;; esac; done
[ $bad = 0 ] && echo "W245 RESULT PASS ($*)" || echo "W245 RESULT FAIL ($*)"; exit $bad
