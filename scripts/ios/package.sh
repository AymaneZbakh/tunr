#!/bin/bash
# Adds to a built TUNR.app what Tauri does not: libmpv, the certificate
# authorities its TLS checks against, and the settings of this first test.
#   scripts/ios/package.sh TUNR.app FRAMEWORK_DIR
set -euo pipefail
app=$1 frameworks=$2
mkdir -p "$app/Frameworks"
cp -R "$frameworks/libmpv.framework" "$app/Frameworks/"
security find-certificate -a -p /System/Library/Keychains/SystemRootCertificates.keychain > "$app/cacert.pem"
[ "$(grep -c 'BEGIN CERTIFICATE' "$app/cacert.pem")" -gt 50 ] || { echo "too few certificate authorities"; exit 1; }
p="$app/Info.plist"
put() { /usr/libexec/PlistBuddy -c "Delete :$1" "$p" 2>/dev/null || true; /usr/libexec/PlistBuddy -c "Add :$1 $2 ${3-}" "$p"; }
# The log can be read in the Files app.
put UIFileSharingEnabled bool true
put LSSupportsOpeningDocumentsInPlace bool true
put NSLocalNetworkUsageDescription string "TUNR plays playlists and streams from devices in your home."
# No phone layout yet: the desktop one needs the long side of the screen.
put UISupportedInterfaceOrientations array
/usr/libexec/PlistBuddy -c "Add :UISupportedInterfaceOrientations:0 string UIInterfaceOrientationLandscapeRight" "$p"
/usr/libexec/PlistBuddy -c "Add :UISupportedInterfaceOrientations:1 string UIInterfaceOrientationLandscapeLeft" "$p"
