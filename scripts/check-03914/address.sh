#!/bin/zsh
# HOSTED MAC ONLY. address.sh <signed Videorc.app> <none|com|app|both>: the update check of a release build with videorc.com, videorc.app, both or neither blocked in /etc/hosts.
# The updater's own log tells the cases apart: "no update: X is the latest" means a host answered with a valid feed;
# "neither videorc.com nor videorc.app could be reached" means none did.
[ "$GITHUB_ACTIONS" = true ] || { echo 'STOP: hosted Mac only'; exit 1; }
SRC=$1; CASE=$2; O=${0:A:h}; P=$O/address-$CASE; mkdir -p $P/Apps $P/profile
ditto $SRC $P/Apps/Videorc.app; APP=$P/Apps/Videorc.app; V=$(defaults read $APP/Contents/Info.plist CFBundleShortVersionString)
CAPJ=$(python3 -I -c 'import json,sys;print(json.dumps(open(sys.argv[1]).read().strip()))' $O/seed-capture.json)
sqlite3 $P/profile/videorc.sqlite3 <<SQL || { echo "FAIL $CASE seed"; exit 1; }
CREATE TABLE app_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL);
INSERT INTO app_settings VALUES ('ui:videorc.onboardingComplete','"creator-ux-v1"','2026-12-23T00:00:00Z');
INSERT INTO app_settings VALUES ('ui:videorc.captureConfig','$CAPJ','2026-12-23T00:00:00Z');
SQL
flush() { sudo dscacheutil -flushcache; sudo killall -HUP mDNSResponder 2>/dev/null; sleep 2; }
unblock() { sudo sed -i '' '/# videorc-address-test/d' /etc/hosts; flush; }
trap 'kill $APP_PID 2>/dev/null; unblock' EXIT
unblock
H=(); [ $CASE = com -o $CASE = both ] && H+=(videorc.com www.videorc.com); [ $CASE = app -o $CASE = both ] && H+=(videorc.app www.videorc.app)
for h in $H; do printf '127.0.0.1 %s # videorc-address-test\n::1 %s # videorc-address-test\n' $h $h | sudo tee -a /etc/hosts > /dev/null; done
flush
for h in www.videorc.com www.videorc.app; do
  c=$(curl -s -m 15 -o /dev/null -w '%{http_code}' https://$h/api/updates/gpui/latest-mac.yml); want=302; [[ " $H " == *" $h "* ]] && want=000
  echo "$CASE: $h answers $c (expected $want)"; [ "$c" = $want ] || { echo "FAIL $CASE block"; exit 1; }
done
env -u VIDEORC_UPDATE_FEED_URL /usr/bin/sandbox-exec -f $O/no-devices-ps.sb $APP/Contents/MacOS/Videorc --profile $P/profile > $P/app.out 2>&1 &
APP_PID=$!
GOOD="no update: $V is the latest"; NONE='neither videorc.com nor videorc.app could be reached'
for i in $(seq 1 150); do grep -rqsE "$GOOD|$NONE|ERROR|error.*updat" $P/app.out $P/profile/logs && break; kill -0 $APP_PID 2>/dev/null || break; sleep 1; done
sleep 3; kill -0 $APP_PID 2>/dev/null || { echo "FAIL $CASE: the app did not stay open"; tail -8 $P/app.out; exit 1; }
echo "$CASE after ${i}s:"; grep -rhsi 'updat' $P/app.out $P/profile/logs | cut -c1-240 | head -10
W=$GOOD; [ $CASE = both ] && W=$NONE
grep -rqsF "$W" $P/app.out $P/profile/logs && echo "PASS $CASE: $W" || { echo "FAIL $CASE: expected: $W"; exit 1; }
