#!/bin/bash
# HOSTED LINUX ONLY. The Linux package: the old version, then the new one on the same profile; a fresh start; a recording through the package's
# own engine and FFmpeg. Runs inside sway (headless, software graphics). No camera, microphone or screen is opened. No step hides a failure.
set -uo pipefail; [ "${GITHUB_ACTIONS:-}" = true ] || { echo "hosted machine only"; exit 9; }
H=$(cd "$(dirname "$0")" && pwd); . "$H/env"; F=$RUNNER_TEMP/files; REC=$RUNNER_TEMP/records; T=$RUNNER_TEMP/work; mkdir -p "$REC" "$T"; bad=()
say(){ echo "[$(date -u +%T)] $*" | tee -a "$REC/check.log"; }
need(){ if [ "$1" = 0 ]; then say "OK    $2"; else say "FAIL  $2"; bad+=("$2"); fi; }
left(){ ps -eo comm | grep -ciE '^videorc'; }
export APPIMAGE_EXTRACT_AND_RUN=1 VIDEORC_DISABLE_AUTO_UPDATE=1
go(){ local exe=$1 n=$2 p=$3 i s='' pid app
  "$exe" --profile "$p" > "$REC/$n.log" 2>&1 & pid=$!
  for i in $(seq 1 240); do ps -eo comm | grep -q '^videorc-backend' && { s=$(awk "BEGIN{print $i/2}"); break; }; kill -0 $pid 2>/dev/null || break; sleep 0.5; done
  [ -n "$s" ]; need $? "$n: the engine starts (after ${s:-no} s)"; sleep 25; kill -0 $pid 2>/dev/null; need $? "$n: the app is still running after 25 s"
  swaymsg -t get_tree | grep -oE '"name": "[^"]*Videorc[^"]*"' | sort -u | tee "$REC/$n.windows"; [ -s "$REC/$n.windows" ]; need $? "$n: a Videorc window is open"
  grim "$REC/$n.png"; grep -iE 'panicked|segfault' "$REC/$n.log" "$p/logs/backend.log" | head -5; ! grep -qiE 'panicked|segfault' "$REC/$n.log" "$p/logs/backend.log"; need $? "$n: no crash in the logs"
  app=$(ps -eo pid,comm | awk '$2=="Videorc"{print $1}' | head -1); kill -TERM "${app:-$pid}"; for i in $(seq 1 60); do [ "$(left)" = 0 ] && break; sleep 0.5; done
  [ "$(left)" = 0 ]; need $? "$n: nothing is left running after the quit"; cp "$p/logs/backend.log" "$REC/$n-backend.log" 2>/dev/null; }
o=$F/Videorc-$OLD-linux-x64.AppImage; n=$F/Videorc-$NEW-linux-x64.AppImage
echo "$OLD_SHA  $o" | sha256sum -c -; need $? "package $OLD is the published one"; echo "$NEW_SHA  $n" | sha256sum -c -; need $? "package $NEW has the expected SHA-256"; chmod +x "$o" "$n"
P=$T/profile; python3 "$H/seed.py" "$P" "$NEW" && python3 "$H/scenes.py" put "$P"; need $? "profile with an old library is ready"
say "--- $OLD, then $NEW on the same profile"
go "$o" old "$P"; go "$n" new "$P"; python3 "$H/kept.py" "$P"; need $? "settings are kept"; python3 "$H/scenes.py" show "$P"; need $? "the three old scenes are kept"
say "--- first start on a fresh profile"; mkdir -p "$T/fresh"; go "$n" fresh "$T/fresh"
say "--- a recording through the package's own engine and FFmpeg (test picture)"
cd "$T"; "$n" --appimage-extract > extract.log 2>&1; b=$(find "$T/squashfs-root" -name videorc-backend -type f | head -1); f=$(find "$T/squashfs-root" -name ffmpeg -type f | head -1); echo "$b $f"; cat "$(find "$T/squashfs-root" -name version.txt | head -1)" 2>/dev/null
node "$H/pkg-record.mjs" "$GITHUB_WORKSPACE" "$b" "$f" "$REC/pkg" 2>&1 | tee "$REC/pkg-record.log" | tail -14; grep -q 'PKG RECORD OK' "$REC/pkg-record.log"; need $? "the package records a test picture"
[ ${#bad[@]} = 0 ] && { say "ALL OK $MODE $OLD -> $NEW"; exit 0; }; say "NOT OK: $(IFS='|'; echo "${bad[*]}")"; exit 1
