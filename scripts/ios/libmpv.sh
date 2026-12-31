#!/bin/bash
# Builds libmpv.framework for iOS out of MPVKit's static LGPL libraries: one
# library of its own that TUNR loads when it starts playing, as on Windows.
#   scripts/ios/libmpv.sh iphoneos|iphonesimulator OUT_DIR
set -euo pipefail
sdk=$1 out=$2
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
mkdir -p "$out/libmpv.framework" "$work/zip" "$work/slices"

fetch() {
  local name=$1 url=$2 sum=$3
  curl -fsSL --retry 3 -o "$work/zip/$name.zip" "$url"
  echo "$sum  $work/zip/$name.zip" | shasum -a 256 -c - > /dev/null || { echo "$name: wrong checksum"; exit 1; }
}
grep -v '^#' "$here/libraries.txt" > "$work/list"
pids=()
while read -r name url sum; do fetch "$name" "$url" "$sum" & pids+=($!); done < "$work/list"
for p in "${pids[@]}"; do wait "$p"; done

args=()
while read -r name _; do
  unzip -q "$work/zip/$name.zip" -d "$work/$name"
  if [ "$sdk" = iphoneos ]; then
    slice=$(find "$work/$name" -type d -name 'ios-arm64*' ! -name '*simulator*' ! -name '*maccatalyst*' | head -1)
  else
    slice=$(find "$work/$name" -type d -name 'ios-*simulator*' | head -1)
  fi
  [ -n "$slice" ] || { echo "$name has nothing for $sdk"; ls -R "$work/$name" | head -40; exit 1; }
  fw=$(find "$slice" -maxdepth 1 -name '*.framework' | head -1)
  if [ -n "$fw" ]; then lib="$fw/$(basename "$fw" .framework)"; else lib=$(find "$slice" -maxdepth 1 -name '*.a' | head -1); fi
  echo "$name: $(file -bL "$lib" | head -1)"
  if [ "$name" = Libmpv ]; then args+=("-Wl,-force_load,$lib"); else args+=("$lib"); fi
done < "$work/list"

[ "$sdk" = iphoneos ] && target=arm64-apple-ios15.0 || target=arm64-apple-ios15.0-simulator
xcrun --sdk "$sdk" clang++ -dynamiclib -target "$target" -isysroot "$(xcrun --sdk "$sdk" --show-sdk-path)" \
  -install_name @rpath/libmpv.framework/libmpv -Wl,-exported_symbol,'_mpv_*' -Wl,-dead_strip \
  "${args[@]}" \
  -framework AVFoundation -framework AudioToolbox -framework CoreAudio -framework CoreFoundation -framework CoreGraphics \
  -framework CoreMedia -framework CoreText -framework CoreVideo -framework Foundation -framework IOSurface -framework Metal -framework OpenGLES \
  -framework QuartzCore -framework Security -framework UIKit -framework VideoToolbox \
  -lbz2 -liconv -lexpat -lresolv -lxml2 -lz \
  -o "$out/libmpv.framework/libmpv"
[ "$sdk" = iphoneos ] && xcrun strip -x "$out/libmpv.framework/libmpv"
cat > "$out/libmpv.framework/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>libmpv</string>
<key>CFBundleIdentifier</key><string>app.tunr.libmpv</string>
<key>CFBundleName</key><string>libmpv</string>
<key>CFBundlePackageType</key><string>FMWK</string>
<key>CFBundleShortVersionString</key><string>1.1.1</string>
<key>CFBundleVersion</key><string>1</string>
<key>MinimumOSVersion</key><string>15.0</string>
</dict></plist>
PLIST
echo "exported: $(xcrun nm -gU "$out/libmpv.framework/libmpv" | grep -c ' _mpv_')"
ls -lh "$out/libmpv.framework"
