#!/bin/bash
# Hosted Mac: the pipe tests with the change and without it, from one build. Run in the repository on fix/mac-pipe-end-held.
# Exit 0 only if the new test is green 20 of 20 with the change and red 20 of 20 without it, and the neighbours are green.
set -u; F=crates/videorc-backend/src/fifo.rs; O=${TRIAL_OUT:-$PWD/trial-out}; mkdir -p "$O"; bad=0
git diff --quiet HEAD || { echo "not the committed source"; exit 9; }
git log --oneline -1; uname -sr; sw_vers 2>/dev/null
# TRIAL_WITHOUT: the end closes where it is dropped, as on main.
python3 -I - "$F" <<'PY' || exit 7
import sys
p=sys.argv[1]; s=open(p).read(); a="        let file = self.0.take();\n        // Without a thread"
assert s.count(a)==1
open(p,'w').write(s.replace(a,'''        if std::env::var_os("TRIAL_WITHOUT").is_some() {
            drop(self.0.take());
            return;
        }
'''+a))
PY
cargo test --config 'profile.dev.package.videorc-backend.debug=false' -p videorc-backend --bin videorc-backend --no-run --message-format=json > "$O/build.json" || { echo "== did not build"; exit 1; }
P=$(python3 -I -c "
import json,sys
print(*[m['executable'] for m in map(json.loads,open(sys.argv[1])) if m.get('executable') and m['profile']['test'] and m['target']['name']=='videorc-backend'])" "$O/build.json")
[ -x "$P" ] || { echo "the test program is missing"; exit 1; }; echo "== build done"
many(){ # test label wanted
  local i ok=0; for i in $(seq 20); do "$P" "$1" > "$O/$1-$2-$i.txt" 2>&1; grep -q '^test result: ok. 1 passed' "$O/$1-$2-$i.txt" && ok=$((ok+1)); done
  echo "$1, $2: $ok of 20 green, wanted ${3:-any}"; [ -z "$3" ] || [ $ok = "$3" ] || bad=1; }
N=the_end_comes_a_moment_after_the_last_bytes
many $N with 20; many many_ends_wait_side_by_side_and_hold_nobody_up with 20
export TRIAL_WITHOUT=1; many $N without 0; unset TRIAL_WITHOUT
echo "how it failed without:"; grep -h -A1 'panicked at' "$O/$N"-without-*.txt | grep 'the end came after' | sort | uniq -c | sort -rn | head -5
[ "$(grep -l 'the end came after' "$O/$N"-without-*.txt | wc -l | tr -d ' ')" = 20 ] || { echo "not all of them for that reason"; bad=1; }
many a_file_waits_for_sound_only_after_a_stop with ""
for t in fifo:: source_audio_tap session_audio; do "$P" $t > "$O/all-${t%::}.txt" 2>&1; c=$?; [ $c = 0 ] || bad=1; echo "== $t ended with $c"; grep '^test result\|FAILED$' "$O/all-${t%::}.txt"; done
echo "== trial $([ $bad = 0 ] && echo held || echo DID NOT HOLD)"; exit $bad
