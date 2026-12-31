#!/bin/bash
# Opens TUNR on a simulated iPhone, adds a made-up playlist served by this Mac,
# plays a channel, and keeps screenshots and the log.
#   scripts/ios/simulator.sh TUNR.app OUT_DIR
set -euo pipefail
app=$1 out=$2
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out/www"
command -v ffmpeg > /dev/null || HOMEBREW_NO_AUTO_UPDATE=1 brew install -q ffmpeg > /dev/null
ffmpeg -v error -y -f lavfi -i testsrc2=size=1280x720:rate=30 -f lavfi -i sine=440 -t 90 -c:v libx264 -preset ultrafast -g 30 \
  -pix_fmt yuv420p -c:a aac -f mpegts "$out/www/one.ts"
printf '#EXTM3U\n#EXTINF:-1 group-title="Test",Channel One\nhttp://127.0.0.1:8123/one.ts\n' > "$out/www/list.m3u"
(cd "$out/www" && exec python3 -m http.server 8123 --bind 127.0.0.1 > "$out/server.log" 2>&1) &
server=$!
trap 'kill $server 2>/dev/null || true' EXIT

# The Keychain only answers an app with an identity.
cat > "$out/entitlements.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>application-identifier</key><string>TEST.app.tunr.player</string>
<key>keychain-access-groups</key><array><string>TEST.app.tunr.player</string></array></dict></plist>
PLIST
codesign -f -s - "$app/Frameworks/libmpv.framework"
codesign -f -s - --entitlements "$out/entitlements.plist" "$app"

phone=$(xcrun simctl list devices available -j | python3 -c '
import json,sys
d=[x for r,l in json.load(sys.stdin)["devices"].items() if "iOS" in r for x in l if x["name"].startswith("iPhone")]
print(d[-1]["udid"])')
xcrun simctl boot "$phone" && xcrun simctl bootstatus "$phone" -b > /dev/null
xcrun simctl install "$phone" "$app"
SIMCTL_CHILD_TUNR_TEST_SCRIPT="$here/simulator.js" xcrun simctl launch --stdout="$out/stdout.log" --stderr="$out/stderr.log" "$phone" app.tunr.player
for i in 1 2 3 4 5 6; do
  sleep 8
  xcrun simctl io "$phone" screenshot "$out/shot-$i.png" > /dev/null 2>&1 || true
done
data=$(xcrun simctl get_app_container "$phone" app.tunr.player data)
cp -R "$data/Documents/logs" "$out/logs" || true
cp ~/Library/Logs/DiagnosticReports/*TUNR* ~/Library/Logs/DiagnosticReports/*tunr* "$out/" 2>/dev/null || true
rm -f "$out/www/one.ts"
cat "$out"/logs/* | tail -80
tail -30 "$out/stderr.log"
grep -q 'test: playing' "$out"/logs/* && echo "TUNR played the channel" || { echo "TUNR did not play the channel"; exit 1; }
