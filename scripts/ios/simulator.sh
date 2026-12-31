#!/bin/bash
# Lets TUNR use itself on a simulated iPhone (ios/TUNR/Trial.swift) with a
# made-up playlist served by this Mac, and keeps screenshots and the log.
#   scripts/ios/simulator.sh TUNR.app OUT_DIR
set -euo pipefail
app=$1 out=$2
mkdir -p "$out/www"
# macOS has no `timeout`.
limit() { perl -e 'alarm shift; exec @ARGV' "$@"; }
phone=$(xcrun simctl list devices available -j | python3 -c '
import json,sys
d=[x for r,l in json.load(sys.stdin)["devices"].items() if "iOS" in r for x in l if x["name"].startswith("iPhone")]
print(d[-1]["udid"])')
xcrun simctl boot "$phone" &
command -v ffmpeg > /dev/null || HOMEBREW_NO_AUTO_UPDATE=1 brew install -q ffmpeg > /dev/null 2>&1
ffmpeg -v error -y -f lavfi -i testsrc2=size=1280x720:rate=30 -f lavfi -i sine=440 -t 90 -c:v libx264 -preset ultrafast -g 30 \
  -pix_fmt yuv420p -c:a aac -f mpegts "$out/www/one.ts"
ffmpeg -v error -y -i "$out/www/one.ts" -c copy "$out/www/film.mp4"
python3 - "$out/www/list.m3u" <<'PY'
import sys
base = "http://127.0.0.1:8123/"
rows = ["#EXTM3U"]
for i, (group, name) in enumerate([("News", "City News"), ("News", "World 24"), ("Sport", "Sport One"), ("Sport", "Arena"), ("Music", "Music Live"), ("Nature", "Deep Ocean")]):
    rows += [f'#EXTINF:-1 group-title="{group}",{name}', f"{base}one.ts?c={i}"]
for i, name in enumerate(["Harbour (2019)", "Lantern (2021)", "Orchard (2015)", "Voyage (2023)"]):
    rows += [f'#EXTINF:-1 group-title="Movies",{name}', f"{base}film.mp4?m={i}"]
for i in range(1, 4):
    rows += [f'#EXTINF:-1 group-title="Series",River Station S01E0{i}', f"{base}film.mp4?s={i}"]
open(sys.argv[1], "w").write("\n".join(rows) + "\n")
PY
(cd "$out/www" && exec python3 -m http.server 8123 --bind 127.0.0.1 > "$out/server.log" 2>&1) &
server=$!
trap 'kill $server 2>/dev/null || true' EXIT
limit 240 xcrun simctl bootstatus "$phone" -b > /dev/null
codesign -f -s - "$app/Frameworks/libmpv.framework"
codesign -f -s - "$app"
limit 120 xcrun simctl install "$phone" "$app"
SIMCTL_CHILD_TUNR_VAULT=memory SIMCTL_CHILD_TUNR_TRIAL_LIST=http://127.0.0.1:8123/list.m3u \
  limit 90 xcrun simctl launch --stdout="$out/stdout.log" --stderr="$out/stderr.log" "$phone" app.tunr.player || echo "launch did not answer"
data=$(xcrun simctl get_app_container "$phone" app.tunr.player data)
seen=0
for _ in $(seq 240); do
  asked=$(cat "$data"/Documents/logs/* 2>/dev/null | grep -o 'test: shot [a-z]*' | sed 's/test: shot //' || true)
  count=$(printf '%s' "$asked" | grep -c . || true)
  if [ "$count" -gt "$seen" ]; then
    seen=$count
    limit 20 xcrun simctl io "$phone" screenshot "$out/$(printf %02d "$count")-$(printf '%s\n' "$asked" | tail -1).png" > /dev/null 2>&1 || echo "no screenshot"
  fi
  grep -qhE 'test: (finished|failed)' "$data"/Documents/logs/* 2>/dev/null && break
  sleep 0.5
done
cp -R "$data/Documents/logs" "$out/logs" || true
cp ~/Library/Logs/DiagnosticReports/*TUNR* "$out/" 2>/dev/null || true
rm -f "$out"/www/one.ts "$out"/www/film.mp4
cat "$out"/logs/* | tail -70
tail -20 "$out/stderr.log" || true
grep -qh 'test: finished' "$out"/logs/* && echo "The trial finished" || { echo "The trial did not finish"; exit 1; }
