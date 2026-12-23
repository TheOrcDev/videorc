#!/bin/zsh
# HOSTED MAC ONLY. blocked-hosted.sh <signed 0.39.14 Videorc.app> <com|app>: with that host blocked in /etc/hosts, does 0.39.14 still reach the PUBLISHED feed (0.39.13) through the other one?
#  A) the signed app as it is: its About page must say "You're on the latest version (0.39.14).", never "Couldn't check" or "Couldn't reach".
#  B) the same program in a copy that says it is 0.39.12 (signed ad hoc): it must find and download 0.39.13. That is a log line, so it doesn't depend on reading the screen.
[ "$GITHUB_ACTIONS" = true ] || { echo 'STOP: hosted Mac only'; exit 1; }
SRC=$1; HOST=$2; O=${0:A:h}; P=$O/blocked-$HOST; rm -rf $P; mkdir -p $P; bad=0; APP_PID=
unblock() { sudo sed -i '' '/# videorc-blocked-test/d' /etc/hosts; sudo dscacheutil -flushcache; sudo killall -HUP mDNSResponder 2>/dev/null; }
trap '[ -n "$APP_PID" ] && kill $APP_PID 2>/dev/null; unblock' EXIT
case $HOST in com) other=app;; app) other=com;; *) echo "com or app"; exit 1;; esac
unblock; for h in videorc.$HOST www.videorc.$HOST; do for ip in 127.0.0.1 ::1; do echo "$ip $h # videorc-blocked-test" | sudo tee -a /etc/hosts > /dev/null; done; done; sudo dscacheutil -flushcache; sudo killall -HUP mDNSResponder; sleep 2
curl -s -m 8 -o /dev/null https://www.videorc.$HOST/ && { echo "FAIL www.videorc.$HOST still answers, the block does not work"; exit 1; }
v=$(curl -sL -m 20 https://www.videorc.$other/api/updates/gpui/latest-mac.yml | awk '/^version:/{print $2}'); echo "blocked: videorc.$HOST. Published feed over videorc.$other says: ${v:-nothing}"; [ -n "$v" ] || { echo "FAIL the other host gives no feed, nothing to test"; exit 1; }
seed() { mkdir -p $1; sqlite3 $1/videorc.sqlite3 "CREATE TABLE app_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL);"; python3 -I - $1/videorc.sqlite3 $O/seed-capture.json <<'PY'
import json,sqlite3,sys
c=sqlite3.connect(sys.argv[1]); t=open(sys.argv[2]).read().strip(); n='2026-12-23T00:00:00Z'
c.executemany('insert into app_settings values (?,?,?)',[('ui:videorc.onboardingComplete','"creator-ux-v1"',n),('ui:videorc.whatsNewLastSeenVersion','"0.39.14-beta.1"',n),('ui:videorc.captureConfig',json.dumps(t),n)]); c.commit()
PY
}
start() { env -u VIDEORC_UPDATE_FEED_URL -u VIDEORC_DISABLE_AUTO_UPDATE /usr/bin/sandbox-exec -f $O/no-devices-ps.sb $1/Contents/MacOS/Videorc --profile $2 > $3 2>&1 & APP_PID=$!; }
stop() { kill $APP_PID 2>/dev/null; for i in {1..20}; do kill -0 $APP_PID 2>/dev/null || break; sleep .5; done; kill -9 $APP_PID 2>/dev/null; APP_PID=; sleep 2; }
# B first: no reading of the screen
B=$P/older/Videorc.app; mkdir -p $P/older; ditto $SRC $B; for k in CFBundleShortVersionString CFBundleVersion; do /usr/libexec/PlistBuddy -c "Set $k 0.39.12" $B/Contents/Info.plist; done; codesign --force --deep -s - $B 2>/dev/null; seed $P/profile-b; start $B $P/profile-b $P/b.out
for i in {1..240}; do grep -rqsE "update $v is downloaded, checked and ready" $P/b.out $P/profile-b/logs && break; kill -0 $APP_PID 2>/dev/null || break; sleep 1; done
l=$(grep -rhsE '\[updater\]' $P/b.out $P/profile-b/logs | sort -u | head -6); if echo "$l" | grep -q "update $v is downloaded, checked and ready"; then echo "PASS B: with videorc.$HOST blocked the program found and downloaded $v over videorc.$other"; else bad=1; echo "FAIL B: no download within 4 minutes. Files in the updater's folder: $(find $P/profile-b/updater -type f 2>/dev/null | xargs ls -la 2>/dev/null | awk '{print $5,$9}' | sed 's#.*/##' | tr '\n' ' ')"; fi; echo "$l" | sed 's/^/   /'; stop
# A is left out: address.sh reads the same answer from the updater's own log.
exit $bad
# A: the signed app itself
A=$P/signed/Videorc.app; mkdir -p $P/signed; ditto $SRC $A; codesign --verify --strict --deep $A || { echo "FAIL the signed copy is broken"; exit 1; }; seed $P/profile-a; start $A $P/profile-a $P/a.out; sleep 25
cat > $P/ocr.swift <<'S'
import Vision
import AppKit
let i = NSImage(contentsOfFile: CommandLine.arguments[1])!.cgImage(forProposedRect: nil, context: nil, hints: nil)!; let r = VNRecognizeTextRequest(); r.recognitionLevel = .accurate; r.usesLanguageCorrection = false; try! VNImageRequestHandler(cgImage: i).perform([r]); for o in r.results ?? [] { print(o.topCandidates(1)[0].string) }
S
click() { osascript -e "tell application \"System Events\" to tell (first process whose unix id is $APP_PID)" -e "set frontmost to true" -e "set hit to (first UI element of (entire contents of window 1) whose (name is \"$1\" or description is \"$1\"))" -e "click hit" -e "end tell" 2>&1 | tail -1; }
echo "   open Settings: $(click Settings)"; sleep 3; echo "   open About: $(click About)"; sleep 6
for i in {1..12}; do screencapture -x $P/about.png; swift $P/ocr.swift $P/about.png > $P/about.txt 2>/dev/null; grep -qiE "latest version|Couldn.t (check|reach)|is available|Downloading" $P/about.txt && break; sleep 5; done
t=$(grep -iE "latest version|Couldn.t (check|reach)|is available|Downloading|Checking" $P/about.txt | tr '\n' ' '); case "$t" in *[Cc]ouldn*) bad=1; echo "FAIL A: the About page says: $t";; *"latest version"*0.39.14*) echo "PASS A: the About page says: $t";; *) bad=1; echo "NOT JUDGED A: the answer was not found on the screen (${t:-nothing}). See about.png and about.txt, B decides then";; esac; stop
exit $bad
