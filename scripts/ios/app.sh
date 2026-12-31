#!/bin/bash
# Builds the native app: the engine (Rust), then the screens (Swift).
#   scripts/ios/app.sh device|simulator     → out/TUNR.ipa
set -euo pipefail
cd "$(dirname "$0")/../.."
if [ "$1" = device ]; then sdk=iphoneos rust=aarch64-apple-ios config=Release cargo=(--release) dir=release
else sdk=iphonesimulator rust=aarch64-apple-ios-sim config=Debug cargo=() dir=debug; fi
export IPHONEOS_DEPLOYMENT_TARGET=16.0
# The engine's build wants the page of the Windows app; this one has none.
mkdir -p dist && [ -f dist/index.html ] || echo '<!doctype html>' > dist/index.html
cargo build --manifest-path src-tauri/Cargo.toml --lib --target "$rust" ${cargo[@]+"${cargo[@]}"}
mkdir -p ios/Frameworks ios/Resources/licenses
cp "src-tauri/target/$rust/$dir/libtunr_lib.a" ios/Frameworks/
cp -R ios-libs/libmpv.framework ios/Frameworks/
cp src-tauri/licenses/* ios/Resources/licenses/
sips -s format png branding/icon/png/tunr-icon-1024.png --out ios/Resources/Assets.xcassets/AppIcon.appiconset/icon.png > /dev/null
# libmpv's TLS cannot see the system's certificate authorities.
security find-certificate -a -p /System/Library/Keychains/SystemRootCertificates.keychain > ios/Resources/cacert.pem
[ "$(grep -c 'BEGIN CERTIFICATE' ios/Resources/cacert.pem)" -gt 50 ] || { echo "too few certificate authorities"; exit 1; }
command -v xcodegen > /dev/null || HOMEBREW_NO_AUTO_UPDATE=1 brew install -q xcodegen
(cd ios && xcodegen generate --quiet)
xcodebuild -project ios/TUNR.xcodeproj -target TUNR -configuration "$config" -sdk "$sdk" SYMROOT="$PWD/ios/build" build > ios-build.log 2>&1 || {
  grep -E "error:|Undefined symbols|referenced from|ld: " -A2 ios-build.log | sort -u | head -80; tail -5 ios-build.log; exit 1; }
grep -E "warning: .*deprecat" ios-build.log | sort -u | head -10 || true
rm -rf out && mkdir -p out/Payload
cp -R "ios/build/$config-$sdk/TUNR.app" out/Payload/
(cd out && zip -qry TUNR.ipa Payload)
ls out/Payload/TUNR.app out/Payload/TUNR.app/Frameworks; ls -lh out/TUNR.ipa
