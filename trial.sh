#!/bin/bash
# Repeats for test/shaky-tests on a hosted Linux machine. Run in the repository, on that branch. Exit 0 only if everything wanted held.
# New versions: green every time, with and without lateness. Old versions (from f3fe8776f, built beside them): red with the same lateness.
set -u; S=crates/videorc-backend/src; A=crates/videorc-app-core/tests; O=${TRIAL_OUT:-$PWD/trial-out}; mkdir -p "$O"
OLD=$(git rev-parse -q --verify f3fe8776f^{commit}) || { echo "f3fe8776f is missing: check out with fetch-depth: 0"; exit 9; }
git diff --quiet HEAD || { echo "not the committed source"; exit 9; }
git log --oneline -1; nproc; bad=0
python3 -I - "$S" "$OLD" <<'PY' || exit 7
import subprocess,sys
S,OLD=sys.argv[1:3]
def old(f): return subprocess.run(['git','show',OLD+':'+S+'/'+f],capture_output=True,text=True,check=True).stdout
def cut(s,start,end):
    i=s.index(start); return s[i:s.index(end,i)+len(end)]
def put(f,name,attr,end,late_at,late,after=False):
    join=late_at+late if after else late+late_at
    p=S+'/'+f; new=open(p).read(); o=old(f)
    a=cut(o,attr+name,end); b=cut(new,attr+name,end)
    assert a!=b and a.count(late_at)==1 and b.count(late_at)==1,(f,a.count(late_at),b.count(late_at))
    a2=a.replace(late_at,join).replace(name,'old_version_'+name)
    b2=b.replace(late_at,join)
    open(p,'w').write(new.replace(b,b2+'\n'+a2))
put('compositor_scene_switch_tests.rs','a_camera_that_is_only_ready_is_never_read_by_the_picture',
 '#[tokio::test(flavor = "multi_thread", worker_threads = 4)]\nasync fn ','\n}\n',
 '    let mut cache = CompositorRenderCache::refresh_initial(&state).await;\n',
 '''    if std::env::var_os("TRIAL_LATE").is_some() {
        let held = state.cameras.entry_showing(Some(&shown.id)).lock_owned().await;
        tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(60)).await; drop(held); });
    }
''',after=True)
put('windows_d3d11_preview_handover.rs','preview_handover_header_reader_never_sees_a_half_written_frame',
 '    #[test]\n    fn ','\n    }\n','        while !writer.is_finished() {\n',
 '        if std::env::var_os("TRIAL_LATE").is_some() { std::thread::sleep(std::time::Duration::from_millis(300)); }\n')
PY
git show "$OLD:$A/fake_backend_supervision.rs" > $A/old_fake_backend_supervision.rs
cargo test --config 'profile.dev.package.videorc-backend.debug=false' -p videorc-backend --bin videorc-backend --no-run --message-format=json > "$O/build.json" || { echo "== the engine tests did not build"; exit 1; }
cargo test -p videorc-app-core --test fake_backend_supervision --test old_fake_backend_supervision --no-run --message-format=json > "$O/build2.json" || { echo "== the supervision tests did not build"; exit 1; }
prog(){ python3 -I -c "
import json,sys
print(*[m['executable'] for m in map(json.loads,open(sys.argv[1])) if m.get('executable') and m['profile']['test'] and m['target']['name']==sys.argv[2]])" "$1" "$2"; }
P=$(prog "$O/build.json" videorc-backend); Q=$(prog "$O/build2.json" fake_backend_supervision); V=$(prog "$O/build2.json" old_fake_backend_supervision)
for p in "$P" "$Q" "$V"; do [ -x "$p" ] || { echo "a test program is missing"; exit 1; }; done; echo "== build done"
green(){ local n=0 f; for f in "$@"; do grep -q '^test result: ok. 1 passed' "$f" && n=$((n+1)); done; echo $n; }
one(){ # name late(yes/no) wanted ("" = only told): 20 runs, 4 at a time
  local n=$1 i got fs=(); local skip=(); case $n in old_version_*) ;; *) skip=(--skip old_version_);; esac
  for i in $(seq 20); do fs+=("$O/$n-$2-$i.txt"); ( [ "$2" = yes ] && export TRIAL_LATE=1; timeout 90 "$P" "$n" "${skip[@]}" > "$O/$n-$2-$i.txt" 2>&1 ) & [ $((i % 4)) = 0 ] && wait; done; wait
  got=$(green "${fs[@]}"); echo "$n, late $2: $got of 20 green, wanted ${3:-any}"; [ -z "$3" ] || [ "$got" = "$3" ] || { bad=1; grep -h -A2 'panicked at\|0 passed\|running 0' "${fs[@]}" | head -8; }; }
for t in a_camera_that_is_only_ready_is_never_read_by_the_picture preview_handover_header_reader_never_sees_a_half_written_frame; do
  one $t no 20; one $t yes 20; one old_version_$t no ""; one old_version_$t yes 0; done
echo "how the old ones failed:"; grep -h -A2 'panicked at' "$O"/old_version_*-yes-1.txt | cut -c1-240
# The supervision file whole, then 20 at once on two cores: the new ones must hold, the old ones are only told.
timeout 600 "$Q" > "$O/super-all.txt" 2>&1; c=$?; [ $c = 0 ] || bad=1; echo "== supervision file ended with $c"; grep '^test result\|FAILED$' "$O/super-all.txt"
for t in a_crash_restarts a_backend_that_outlives; do for w in new old; do
  p=$Q; [ $w = old ] && p=$V; fs=(); for i in $(seq 20); do fs+=("$O/$t-$w-$i.txt"); timeout 180 taskset -c 0,1 "$p" $t > "$O/$t-$w-$i.txt" 2>&1 & done; wait
  got=$(green "${fs[@]}"); echo "$t, $w, 20 at once on two cores: $got of 20 green"; [ $w = old ] || [ "$got" = 20 ] || bad=1
  [ "$got" = 20 ] || grep -h -A2 'panicked at' "${fs[@]}" | cut -c1-240 | head -6; done; done
timeout 900 "$P" --skip old_version_ scene_switch_tests preview_handover > "$O/neighbours.txt" 2>&1; c=$?; [ $c = 0 ] || bad=1; echo "== neighbours ended with $c"; grep '^test result\|FAILED$' "$O/neighbours.txt"
echo "== trial $([ $bad = 0 ] && echo held || echo DID NOT HOLD)"; exit $bad
