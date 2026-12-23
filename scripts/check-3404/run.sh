#!/bin/bash
# (Windows: the test pattern only, there is no stand-in window for it.)
# run.sh <folder with Videorc, videorc-backend, videorc-mcp> <fix|control>. Hosted Mac only.
# fix: every line must PASS. control (0.39.13): the lines with only Clips and captions or Point on must FAIL with SENT.
set -uo pipefail
[ "${GITHUB_ACTIONS:-}" = true ] || { echo "hosted Mac only"; exit 9; }
B=$1; WHAT=$2; H=$PWD/scripts/check-3404; mkdir -p "$H/tools"
KINDS="window pattern"; APP=Videorc
if [ "${RUNNER_OS:-}" = Windows ]; then KINDS=pattern; APP=Videorc.exe; B=$(cygpath -m "$B"); H=$(cygpath -m "$H"); RUNNER_TEMP=$(cygpath -m "$RUNNER_TEMP")
else swiftc -O "$H/standin.swift" -o "$H/tools/standin" || exit 9; fi
verdict() { # $1 = printed lines, $2 = exit code
  if grep -q "the run stopped" "$1"; then echo "NO VERDICT: the run stopped"; return 2; fi
  if grep -q "(0 sound packets in the app)" "$1"; then echo "NO VERDICT: no sound in the app"; return 2; fi
  if [ "$WHAT" = fix ]; then
    [ "$2" = 0 ] && ! grep -q "^FAIL" "$1" && [ "$(grep -c '^PASS' "$1")" -ge 8 ] && { echo "VERDICT fix: PASS"; return 0; }
    echo "VERDICT fix: FAIL"; return 1
  fi
  local n; n=$(grep -cE "^FAIL (Captions|Point).*only Clips running.*SENT" "$1")
  grep -qE "^PASS Everything off" "$1" && [ "$n" -ge 2 ] && { echo "VERDICT control: sends, as it must ($n lines)"; return 0; }
  echo "VERDICT control: did NOT send as expected ($n lines), so a PASS of the fix would prove nothing"; return 1
}
r=2
for s in $KINDS; do
  O=$RUNNER_TEMP/only-$s; mkdir -p "$O"
  echo "=== $WHAT, picture: $s"
  env VIDEORC_APP=gpui VIDEORC_GPUI_APP_BINARY="$B/$APP" VIDEORC_SMOKE_OUTPUT_DIR="$O" TOOLS="$H/tools" SPEECH="$H/look-at-this.wav" \
    $([ $s = pattern ] && echo SOURCE=pattern) node "$H/clipsonly.mjs" 2>&1 | tee "$RUNNER_TEMP/lines-$s.txt"
  verdict "$RUNNER_TEMP/lines-$s.txt" "${PIPESTATUS[0]}"; r=$?
  [ $r = 2 ] || break
  echo "--- the app's own log, last lines"; find "$O" -name 'backend.log' -exec tail -40 {} \; | cut -c1-300
done
mkdir -p "$RUNNER_TEMP/numbers"; cp "$RUNNER_TEMP"/lines-*.txt "$RUNNER_TEMP/numbers/"; for s in window pattern; do [ -f "$RUNNER_TEMP/only-$s/clipsonly.json" ] && cp "$RUNNER_TEMP/only-$s/clipsonly.json" "$RUNNER_TEMP/numbers/clipsonly-$s.json"; done
exit $r
