#!/bin/bash
# Lets TUNR use itself on a simulated iPhone or iPad (ios/TUNR/Trial.swift) with a
# made-up playlist served by this Mac, and keeps screenshots and the log.
#   scripts/ios/simulator.sh TUNR.app OUT_DIR iPhone|iPad
set -euo pipefail
app=$1 out=$2 device=$3
mkdir -p "$out/www"
# macOS has no `timeout`.
limit() { perl -e 'alarm shift; exec @ARGV' "$@"; }
phone=$(xcrun simctl list devices available -j | device=$device python3 -c '
import json,os,sys
d=[x for r,l in json.load(sys.stdin)["devices"].items() if "iOS" in r for x in l if x["name"].startswith(os.environ["device"])]
print(d[-1]["udid"])')
xcrun simctl boot "$phone" &
for _ in 1 2 3; do
  command -v ffmpeg > /dev/null && break
  HOMEBREW_NO_AUTO_UPDATE=1 brew install -q ffmpeg > "$out/brew.log" 2>&1 || { tail -5 "$out/brew.log"; sleep 5; }
done
ffmpeg -v error -y -f lavfi -i testsrc2=size=1280x720:rate=30 -f lavfi -i sine=440 -t 300 -c:v libx264 -preset ultrafast -g 30 \
  -pix_fmt yuv420p -c:a aac -f mpegts "$out/www/one.ts"
ffmpeg -v error -y -i "$out/www/one.ts" -c copy -movflags +faststart "$out/www/film.mp4"
for i in $(seq 0 11); do
  ffmpeg -v error -y -f lavfi -i "testsrc2=size=300x450,hue=h=$((i * 30))" -frames:v 1 "$out/www/poster$i.jpg"
done
ffmpeg -v error -y -f lavfi -i "testsrc2=size=1280x720" -frames:v 1 "$out/www/wide.jpg"
python3 - "$out/www/list.m3u" <<'PY'
import datetime, os, sys
base = "http://127.0.0.1:8123/"
rows = [f'#EXTM3U url-tvg="{base}guide.xml"']
guide = []
for i, (group, name) in enumerate([("News", "City News"), ("News", "World 24"), ("Sport", "Sport One"), ("Sport", "Arena"), ("Music", "Music Live"), ("Nature", "Deep Ocean")]):
    # The first keeps what was on, the last is not in the guide.
    kept = ' catchup="append" catchup-days="2" catchup-source="&from={utc}"' if i == 0 else ""
    logo = f' tvg-logo="{base}poster{i}.jpg"' if i < 3 else ""
    rows += [f'#EXTINF:-1 tvg-id="c{i}"{logo}{kept} group-title="{group}",{name}', f"{base}one.ts?c={i}"]
    if i == 5:
        continue
    guide.append(f'<channel id="c{i}"><display-name>{name}</display-name></channel>')
    at = datetime.datetime.now(datetime.timezone.utc).replace(hour=0, minute=0, second=0, microsecond=0) - datetime.timedelta(days=2)
    shows, n = ["Morning Report", "The Long Way Home", "Kitchen Table", "World Today", "Late Match", "Quiet Rivers"], 0
    while n < 220:
        end = at + datetime.timedelta(minutes=[30, 60, 45, 15, 90, 25][(n + i) % 6])
        guide.append(f'<programme channel="c{i}" start="{at:%Y%m%d%H%M%S} +0000" stop="{end:%Y%m%d%H%M%S} +0000"><title>{shows[(n * 5 + i) % 6]}</title>'
                     f'<desc>A made-up programme, number {n}, to see how the guide shows what something is about.</desc><category>{group}</category></programme>')
        at, n = end, n + 1
names = [f"{a} {b}" for a in ["Quiet", "Golden", "Hidden", "Winter", "Paper", "Silver"] for b in ["Harbour", "Lantern", "Orchard", "Voyage", "Garden", "Signal", "Bridge", "Summit", "Mirror", "Island"]]
for i, name in enumerate(names):
    rows += [f'#EXTINF:-1 tvg-logo="{base}poster{i % 12}.jpg" group-title="{["Drama", "Comedy", "Action"][i % 3]}",{name} ({1990 + i % 35})', f"{base}film.mp4?m={i}"]
for language in ["EN", "FR"]:
    for i in range(1, 4):
        rows += [f'#EXTINF:-1 group-title="Series",{language} - River Station S01E0{i}', f"{base}film.mp4?s={language}{i}"]
open(sys.argv[1], "w").write("\n".join(rows) + "\n")
open(os.path.join(os.path.dirname(sys.argv[1]), "guide.xml"), "w").write("<tv>" + "\n".join(guide) + "</tv>\n")
PY
# Sends parts of a file when asked, as providers do (http.server does not).
cat > "$out/server.py" <<'PY'
import http.server, os, re, sys, time
class Files(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        path = self.translate_path(self.path)
        if not os.path.isfile(path):
            return self.send_error(404)
        # Some providers refuse a film asked for otherwise than players do.
        if path.endswith("film.mp4") and not self.headers.get("Range"):
            return self.send_error(406)
        size = os.path.getsize(path)
        part = re.match(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        start = int(part[1]) if part else 0
        end = min(int(part[2]), size - 1) if part and part[2] else size - 1
        if start >= size:
            return self.send_error(416)
        self.send_response(206 if part else 200)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(end - start + 1))
        if part:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        with open(path, "rb") as f:
            f.seek(start)
            left = end - start + 1
            slow = path.endswith(".m3u")  # long enough to see its import
            try:
                while left and (data := f.read(min(size // 12 + 1 if slow else 65536, left))):
                    self.wfile.write(data)
                    time.sleep(0.6 if slow else 0)
                    left -= len(data)
            except (BrokenPipeError, ConnectionResetError):
                pass
os.chdir(sys.argv[1])
http.server.ThreadingHTTPServer(("127.0.0.1", 8123), Files).serve_forever()
PY
python3 "$out/server.py" "$out/www" > "$out/server.log" 2>&1 &
server=$!
trap 'kill $server 2>/dev/null || true' EXIT
limit 240 xcrun simctl bootstatus "$phone" -b > /dev/null
codesign -f -s - "$app/Frameworks/libmpv.framework"
codesign -f -s - "$app"
# The first picture takes long: not one of the trial's.
limit 60 xcrun simctl io "$phone" screenshot "$out/first.png" > /dev/null 2>&1 || true
rm -f "$out/first.png"
limit 120 xcrun simctl install "$phone" "$app"
SIMCTL_CHILD_TUNR_VAULT=memory SIMCTL_CHILD_TUNR_TRIAL_LIST=http://127.0.0.1:8123/list.m3u \
  limit 90 xcrun simctl launch --stdout="$out/stdout.log" --stderr="$out/stderr.log" "$phone" app.tunr.player || echo "launch did not answer"
data=$(xcrun simctl get_app_container "$phone" app.tunr.player data)
seen=0
clips=0
for _ in $(seq 700); do
  asked=$(cat "$data"/Documents/logs/* 2>/dev/null | grep -o 'test: shot [a-z]*' | sed 's/test: shot //' || true)
  count=$(printf '%s' "$asked" | grep -c . || true)
  if [ "$count" -gt "$seen" ]; then
    seen=$count
    limit 20 xcrun simctl io "$phone" screenshot "$out/$(printf %02d "$count")-$(printf '%s\n' "$asked" | tail -1).png" > /dev/null 2>&1 || echo "no screenshot"
    touch "$data/tmp/trial-shot-$count"
  fi
  filmed=$(cat "$data"/Documents/logs/* 2>/dev/null | grep -o 'test: clip [a-z]*' | sed 's/test: clip //' || true)
  if [ "$(printf '%s' "$filmed" | grep -c . || true)" -gt "$clips" ]; then
    clips=$((clips + 1))
    clip=$out/$(printf '%s\n' "$filmed" | tail -1)
    xcrun simctl io "$phone" recordVideo --codec h264 --force "$clip.mp4" > "$clip.log" 2>&1 & filming=$!
    for _ in $(seq 40); do grep -q "Recording started" "$clip.log" && break; sleep 0.5; done
    touch "$data/tmp/trial-filming-$clips"
    for _ in $(seq 60); do
      [ "$(cat "$data"/Documents/logs/* 2>/dev/null | grep -c 'test: cut' || true)" -ge "$clips" ] && break
      sleep 0.5
    done
    kill -INT $filming || true
    # It sometimes never ends by itself.
    for _ in $(seq 20); do kill -0 $filming 2>/dev/null || break; sleep 0.5; done
    kill -9 $filming 2>/dev/null || true
    wait $filming 2>/dev/null || true
    touch "$data/tmp/trial-filmed-$clips"
    # Every picture of the menu's movements, side by side.
    ffmpeg -v error -y -i "$clip.mp4" -vf "fps=12,scale=200:-1,tile=12x7" -frames:v 1 "$clip-frames.png" || true
  fi
  grep -qhE 'test: (finished|failed)' "$data"/Documents/logs/* 2>/dev/null && break
  sleep 0.5
done
cp -R "$data/Documents/logs" "$out/logs" || true
cp ~/Library/Logs/DiagnosticReports/*TUNR* "$out/" 2>/dev/null || true
rm -f "$out"/www/one.ts "$out"/www/film.mp4
cat "$out"/logs/* | tail -90
tail -20 "$out/stderr.log" || true
grep -qh 'test: finished' "$out"/logs/* && echo "The trial finished" || { echo "The trial did not finish"; exit 1; }
