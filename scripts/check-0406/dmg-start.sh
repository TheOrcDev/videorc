#!/bin/zsh
# HOSTED MAC ONLY. dmg-start.sh <dmg> <version>: install from the signed DMG, open it like a user on a fresh profile, main window, engine, quit, no crash report.
[ "$GITHUB_ACTIONS" = true ] || { echo 'hosted Mac only'; exit 1; }
D=$1; V=$2; O=$RUNNER_TEMP/dmgstart; P=$O/profile; A=/Applications/Videorc.app; mkdir -p $P; bad=0
say() { echo "[$(date -u +%H:%M:%S)] $*"; }
need() { if [ $1 = 0 ]; then say "OK    $2"; else say "FAIL  $2"; bad=1; fi; }
[ ! -e $A ] || { echo "Videorc is already installed here"; exit 1; }
xcrun stapler validate $D >/dev/null 2>&1; need $? "the DMG carries Apple's ticket"
spctl -a -vv -t open --context context:primary-signature $D 2>&1 | grep -q 'source=Notarized Developer ID'; need $? "macOS accepts the DMG"
m=$(hdiutil attach -nobrowse -readonly $D | grep -o '/Volumes/.*' | tail -1); [ -d "$m/Videorc.app" ]; need $? "the DMG opens ($m)"
ditto "$m/Videorc.app" $A; need $? "copied to Applications"; hdiutil detach "$m" >/dev/null
[ "$(defaults read $A/Contents/Info.plist CFBundleShortVersionString)" = $V ]; need $? "version $V"
codesign --verify --strict --deep $A; need $? "signature"; spctl -a -vv -t exec $A 2>&1 | grep -q 'source=Notarized Developer ID'; need $? "macOS accepts the app"
touch $O/start; open -n $A --env VIDEORC_DISABLE_AUTO_UPDATE=1 --args --profile $P; need $? "open"
pid=; for i in {1..60}; do pid=$(pgrep -f "^$A/Contents/MacOS/Videorc" | head -1); [ -n "$pid" ] && pgrep -P $pid videorc-backend >/dev/null && break; sleep 1; done
[ -n "$pid" ] && pgrep -P $pid videorc-backend >/dev/null; need $? "app $pid and its engine run (after $i s)"; sleep 30
kill -0 $pid 2>/dev/null; need $? "still running 30 s later"; b=$(pgrep -P $pid videorc-backend); [ "$(echo $b | wc -w | tr -d ' ')" = 1 ]; need $? "one engine ($b)"
w=$(osascript -l JavaScript -e "ObjC.import('CoreGraphics'); ObjC.bindFunction('CFMakeCollectable',['id',['void *']]); var l=ObjC.deepUnwrap(\$.CFMakeCollectable(\$.CGWindowListCopyWindowInfo(1,0))); JSON.stringify(l.filter(x=>x.kCGWindowOwnerPID==$pid&&x.kCGWindowLayer==0).map(x=>[Math.round(x.kCGWindowBounds.Width),Math.round(x.kCGWindowBounds.Height)]))")
say "windows on screen: $w"; echo "$w" | python3 -I -c 'import json,sys;sys.exit(0 if any(a>=600 and b>=400 for a,b in json.load(sys.stdin)) else 1)'; need $? "the main window is there"
screencapture -x $O/screen.png
osascript -l JavaScript -e "ObjC.import('AppKit'); \$.NSRunningApplication.runningApplicationWithProcessIdentifier($pid).terminate" >/dev/null; for i in {1..60}; do kill -0 $pid 2>/dev/null || break; sleep 0.5; done
! kill -0 $pid 2>/dev/null; need $? "quits by itself"; sleep 5; ! pgrep -f "^$A/" >/dev/null; need $? "nothing is left running"
c=$(find ~/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports -newer $O/start -iname '*videorc*' 2>/dev/null); [ -z "$c" ]; need $? "no crash report $c"
cp -R $P/logs $O/ 2>/dev/null; grep -hiE 'panicked' $O/logs/* && need 1 "no panic in the logs"
[ $bad = 0 ] && say "ALL OK: DMG $V" || { say "NOT OK"; tail -30 $O/logs/*; exit 1; }
