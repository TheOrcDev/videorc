#!/bin/zsh
# 0.40.6: update-hosted.sh <feed folder|live> <old version> <sandbox|plain>. plain leaves sandbox-exec out (a hosted Mac has no camera or microphone; the profile keeps every device off either way).
# HOSTED MAC ONLY (GitHub runner). update-hosted.sh <feed folder>: that folder is served on 127.0.0.1. update-hosted.sh live: the published feed, no VIDEORC_UPDATE_FEED_URL (only once 0.39.14 is public).
# Differs from the owner's-Mac version: no waiting for a quiet Mac, downloads the published old version itself, works in its own folder.
# loopback update proof on the release Mac, run in a GUI terminal session, no real devices.
# Published, signed 0.39.12 on a seeded profile with every device off, started under a sandbox that
# denies camera and microphone, reads a loopback feed with the signed 0.39.13, installs it at a
# normal quit, then the swapped copy is started the same way. A watcher on Control Center's sensor
# log stops the app by its recorded PID at the first camera or microphone entry.
export PATH=/usr/local/bin:/opt/homebrew/bin:$PATH
[ "$GITHUB_ACTIONS" = true ] || { echo 'STOP: this version is for a hosted Mac only'; exit 1; }
O=${0:A:h}
MODE=${3:-sandbox}
P=$O/proof-$2-$MODE
PROFILE=$P/profile
FEED=${1:?feed folder}
SB=$O/no-devices-ps.sb
LOG=$P/proof.log
OLD=$2; NEW=0.40.6
case $OLD in
  0.39.14) OLD_ZIP_SHA=8ae9a125595d8f7c2e7571834ba1bc44c415418a307843ad19effeb495d6ec30;;
  0.39.15) OLD_ZIP_SHA=5ff0991318d061800ba2bbadbe0fa8b42f2303c2e82c9c4cd56d4a5e895286af;;
  0.39.16) OLD_ZIP_SHA=30deff0d2750e0cda8aa1d17746abaf92fd709ee3f2c9e0514f46a711d76eb5a;;
  0.40.0) OLD_ZIP_SHA=6babded39a9c89caee56365c6b0e44578a2eae4b7f3933f0ba9a884d99cc7f49;;
  0.40.1) OLD_ZIP_SHA=3009281fc5913b1273f20b4904df64b1a3f6cbd621ca7492679febb50d35f377;;
  0.40.2) OLD_ZIP_SHA=2a8037acf6101081acbff90b242dc75327e64a29db906adf8fa14b429c684b16;;
  0.40.3) OLD_ZIP_SHA=cc044061a547155e3ad9834a0144559c801aaa06b6961e18b6c2471fb716cdd8;;
  0.40.4) OLD_ZIP_SHA=b1de6d08b9f0928a02154ec2bbe2ca287b5c80a8959f732e32ecece3184f59b4;;
  0.40.5) OLD_ZIP_SHA=4e8e7ff22361b2c534af146d4ab6a42b86c65920d3ce304e46d11f5051524362;;
  *) echo "unknown old version"; exit 1;;
esac
[ -e $P ] && mv $P $P.$(date +%s)
mkdir -p $P/Apps $PROFILE $P/old
exec > $LOG 2>&1
sleep 5 # a copy stopped just before this one may still be going
say() { echo "[$(date -u +%H:%M:%S)] $*"; }
stop_pid() { [ -n "$1" ] || return 0; local k; k=($(pgrep -P $1)); kill $1 $k 2>/dev/null; return 0; }
cleanup() { [ -n "$SRV" ] && kill $SRV 2>/dev/null; [ -n "$WATCH" ] && kill $WATCH 2>/dev/null; [ -n "$STREAM" ] && kill $STREAM 2>/dev/null; }
diag() { # why it failed, in the app's own words
  say "updater lines:"; grep -hs '\[updater\]' $P/app1.out $P/app2.out | cut -c1-300 | head -20
  say "processes:"; ps -axo pid,ppid,etime,command | grep -i videorc | grep -v grep | cut -c1-200
  for f in $P/app1.out $P/app2.out $P/feed-server.log $PROFILE/logs/*(N); do echo "--- $f"; tail -40 $f | cut -c1-300; done
}
fail() { say "FAIL: $*"; diag; stop_pid $(cat $P/app.pid 2>/dev/null); cleanup; echo FAIL > $P/result; exit 1; }
idle() { echo $(( $(ioreg -c IOHIDSystem -d 4 | grep -o '"HIDIdleTime" = [0-9]*' | head -1 | grep -o '[0-9]*$') / 1000000000 )); }
SENSOR='process == "ControlCenter" AND eventMessage BEGINSWITH "Active activity attributions changed"'
START_LOCAL=$(date '+%Y-%m-%d %H:%M:%S')

[ -f $SB ] && grep -q 'deny device-camera' $SB && grep -q 'deny device-microphone' $SB || fail "sandbox profile"
for d in device-camera device-microphone; do
  r=$(sandbox-exec -f $SB /usr/bin/python3 -I -c 'import ctypes,os,sys;print(ctypes.CDLL(None).sandbox_check(os.getpid(),sys.argv[1].encode(),0))' $d)
  r0=$(/usr/bin/python3 -I -c 'import ctypes,os,sys;print(ctypes.CDLL(None).sandbox_check(os.getpid(),sys.argv[1].encode(),0))' $d)
  say "macOS says $d: inside the sandbox $r, outside $r0 (1 = denied, 0 = allowed)"
  [ "$r" = 1 ] || fail "$d is not denied in the sandbox"
done
[ $FEED = live ] || [ -f $FEED/latest-mac.yml ] || fail "no feed"
pgrep -x Videorc >/dev/null && fail "a Videorc is already running"; pgrep -x OBS >/dev/null && fail "OBS is running"

say "published $OLD zip"
curl -sSfL -o $P/old/a.zip https://www.videorc.com/api/updates/gpui/Videorc-$OLD-mac-arm64.zip || fail "download $OLD"
got=$(shasum -a 256 $P/old/a.zip | cut -d' ' -f1)
[ "$got" = "$OLD_ZIP_SHA" ] || fail "$OLD zip sha $got"
ditto -x -k $P/old/a.zip $P/Apps || fail unzip
APP=$P/Apps/Videorc.app
say "old version $(defaults read $APP/Contents/Info.plist CFBundleShortVersionString)"
codesign --verify --strict --deep $APP && say "old copy codesign strict OK" || fail "old codesign"

say "seed profile: camera, microphone, screen, system audio and Clips off, no device ids, no scenes"
DB=$PROFILE/videorc.sqlite3
NOW=$(date -u +%Y-%m-%dT%H:%M:%SZ)
CAPJ=$(python3 -I -c 'import json,sys;t=open(sys.argv[1]).read().strip();json.loads(t);print(json.dumps(t))' $O/seed-capture.json) || fail "seed json"
sqlite3 $DB <<SQL || fail seed
CREATE TABLE IF NOT EXISTS app_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL);
INSERT INTO app_settings VALUES ('ui:videorc.onboardingComplete','"creator-ux-v1"','$NOW');
INSERT INTO app_settings VALUES ('ui:videorc.whatsNewLastSeenVersion','"$NEW-beta.1"','$NOW');
INSERT INTO app_settings VALUES ('ui:videorc.captureConfig','$CAPJ','$NOW');
INSERT INTO app_settings VALUES ('ui:w42.proofMarker','"kept-$NEW"','$NOW');
INSERT INTO app_settings VALUES ('stored_stream_credentials_scrubbed','true','$NOW');
INSERT INTO app_settings VALUES ('stored_stream_credentials_purged','true','$NOW');
SQL
devices_off() { # reads the profile back; fails unless every device is still off and no id is stored
  python3 -I - $DB <<'PY'
import json,sqlite3,sys
c=sqlite3.connect("file:%s?mode=ro"%sys.argv[1],uri=True)
v=json.loads(c.execute("select value_json from app_settings where key='ui:videorc.captureConfig'").fetchone()[0])
if isinstance(v,str): v=json.loads(v)
s=v.get("sources",{}); bad=[k for k in("cameraOff","captureOff","microphoneOff") if s.get(k) is not True]
ids=[k for k in("cameraId","microphoneId","screenId","windowId") if s.get(k)]
if v.get("audio",{}).get("systemAudioEnabled") is not False: bad.append("systemAudio")
if v.get("replayBuffer",{}).get("enabled") is not False: bad.append("clips")
print("devices off:",not bad,"ids stored:",ids or "none",bad or "")
sys.exit(1 if bad or ids else 0)
PY
}
say "$(devices_off)"; devices_off >/dev/null || fail "profile is not device-free"

if [ $FEED != live ]; then
PORT=$(python3 -I -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
python3 -I -m http.server $PORT --bind 127.0.0.1 --directory $FEED > $P/feed-server.log 2>&1 &
SRV=$!
sleep 1
# On a hosted Mac the server can take half a minute to start listening (it looks up the host name first).
for i in $(seq 1 120); do curl -sf -m 5 http://127.0.0.1:$PORT/latest-mac.yml > $P/feed-answer.yml && break; sleep 1; done
grep -qx "version: $NEW" $P/feed-answer.yml || fail "the feed server does not answer"
say "feed server answers after ${i} tries: $(head -1 $P/feed-answer.yml)"
fi

say "sensor watcher"
: > $P/sensor.log
/usr/bin/log stream --style compact --info --predicate "$SENSOR" > $P/sensor.log 2>&1 &
STREAM=$!
( while :; do
    if grep -E 'cam:|mic:' $P/sensor.log | grep -v 'Filtering the log' | grep -q .; then
      p=$(cat $P/app.pid 2>/dev/null); [ -n "$p" ] && kill $p $(pgrep -P $p) 2>/dev/null
      echo "$(date -u +%H:%M:%S) camera or microphone seen, stopped pid $p" > $P/SENSOR-TRIPPED; exit
    fi
    sleep 0.2
  done ) &
WATCH=$!
sleep 3
kill -0 $STREAM 2>/dev/null || fail "sensor log stream did not start"
grep -q 'Filtering the log' $P/sensor.log || fail "sensor log stream gave no header"
tripped() { [ -e $P/SENSOR-TRIPPED ] && fail "$(cat $P/SENSOR-TRIPPED)"; kill -0 $STREAM 2>/dev/null || fail "watcher died"; }

BOX=(/usr/bin/sandbox-exec -f $SB); [ $MODE = plain ] && BOX=()
launch() { # $1 = output file
  local -a E; [ $FEED = live ] || E=(VIDEORC_UPDATE_FEED_URL=http://127.0.0.1:$PORT/)
  env $E \
    $BOX $APP/Contents/MacOS/Videorc --profile $PROFILE > $1 2>&1 &
  APP_PID=$!; echo $APP_PID > $P/app.pid
  say "app pid $APP_PID: $(sleep 1; ps -o command= -p $APP_PID)"
}
quit_app() {
  osascript -l JavaScript -e "ObjC.import('AppKit'); var a = \$.NSRunningApplication.runningApplicationWithProcessIdentifier($APP_PID); a.isNil() ? 'none' : a.terminate" || fail "terminate"
  for i in $(seq 1 60); do kill -0 $APP_PID 2>/dev/null || break; sleep 0.5; done
  kill -0 $APP_PID 2>/dev/null && return 1; return 0
}

engine_up() { # $1 = output file, $2 = version: the engine must be ready and stay up 25 s
  for i in $(seq 1 60); do tripped; grep -qE "$READY" $1 && break; sleep 1; done
  grep -qE "$READY" $1 || fail "$2 engine never became ready"
  for i in $(seq 1 25); do tripped; sleep 1; done
  local b; b=$(pgrep -P $APP_PID videorc-backend | head -1); [ -n "$b" ] || fail "$2 engine is not running"
  grep -q "exited before READY" $1 && fail "$2 engine failed a start"
  say "$2 engine ready and running, pid $b, sandboxed: $(/usr/bin/python3 -I -c 'import ctypes,sys;L=ctypes.CDLL(None);print("camera",L.sandbox_check(int(sys.argv[1]),b"device-camera",0),"microphone",L.sandbox_check(int(sys.argv[1]),b"device-microphone",0))' $b)"
}
READY='Backend ready · pid|Backend generation 1 ready: pid'
say "start $OLD ($MODE), --profile $PROFILE"
launch $P/app1.out
ready=""
R='is downloaded, checked and ready|downloaded and ready|ready to install'
for i in $(seq 1 240); do
  tripped
  if grep -rqs -E "$R" $P/app1.out $PROFILE/logs $PROFILE 2>/dev/null; then ready=1; break; fi
  kill -0 $APP_PID 2>/dev/null || fail "app exited before the update was ready"
  sleep 1
done
[ -n "$ready" ] || fail "no ready line in 4 min"
say "update ready: $(grep -rhs -E "$R" $P/app1.out $PROFILE 2>/dev/null | head -1)"
grep -s "GET " $P/feed-server.log | sed 's/^/  feed: /'
say "$(devices_off)"

engine_up $P/app1.out $OLD
say "$(devices_off)"
say "normal quit by pid"
T0=$(date +%s)
quit_app || fail "app did not quit in 30 s"
say "app exited after $(( $(date +%s) - T0 )) s"
for i in $(seq 1 120); do
  v=$(defaults read $APP/Contents/Info.plist CFBundleShortVersionString 2>/dev/null)
  [ "$v" = "$NEW" ] && break; sleep 0.5
done
say "bundle reads $v $(( $(date +%s) - T0 )) s after the quit"
[ "$v" = "$NEW" ] || fail "bundle still $v"
sleep 8
pgrep -f "^$APP/Contents/MacOS/Videorc" && fail "the app came back by itself, outside the sandbox"
say "no relaunch by the updater, as the code says for an install at quit"
codesign --verify --strict --deep $APP && say "swapped copy: codesign strict OK" || fail "codesign"
spctl -a -vvv -t exec $APP 2>&1 | sed 's/^/  spctl: /'
xcrun stapler validate $APP 2>&1 | tail -1 | sed 's/^/  stapler: /'
say "$(devices_off)"; devices_off >/dev/null || fail "profile changed"

say "start $NEW ($MODE), same profile"
launch $P/app2.out
for i in $(seq 1 60); do tripped; grep -rqs "last install:" $P/app2.out $PROFILE 2>/dev/null && break; sleep 1; done
engine_up $P/app2.out $NEW
kill -0 $APP_PID 2>/dev/null || fail "$NEW did not stay open"
say "$(grep -rhs 'last install:' $P/app2.out $PROFILE 2>/dev/null | tail -1)"
marker=$(sqlite3 $DB "select value_json from app_settings where key='ui:w42.proofMarker'")
say "settings marker after the update: $marker"
[ "$marker" = "\"kept-$NEW\"" ] || fail "marker"
say "$(devices_off)"
quit_app || { say "NOTE: $NEW did not quit in 30 s, stopped by pid"; stop_pid $APP_PID; }
sleep 3; tripped
cleanup
say "app lines about opening a camera or microphone: $(cat $P/app1.out $P/app2.out | grep -ciE 'source=(camera|microphone)|kind=(camera|microphone)|opened (camera|microphone)')"
say "live sensor entries with cam:/mic: $(grep -v 'Filtering the log' $P/sensor.log | grep -cE 'cam:|mic:')"
/usr/bin/log show --start "$START_LOCAL" --style compact --info --predicate "$SENSOR" > $P/sensor-after.log 2>&1
say "sensor history for the whole test: cam:/mic: $(grep -v 'Filtering the log' $P/sensor-after.log | grep -cE 'cam:|mic:'), scr: $(grep -v 'Filtering the log' $P/sensor-after.log | grep -c 'scr:')"
grep -v 'Filtering the log' $P/sensor-after.log | grep -q 'scr:' && fail "sensor history shows a screen capture"
grep -v 'Filtering the log' $P/sensor-after.log | grep -qE 'cam:|mic:' && fail "sensor history shows a device"
echo DONE > $P/result
say DONE
