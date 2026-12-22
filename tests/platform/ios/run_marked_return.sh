#!/bin/sh
# Run against a booted iOS simulator. Pass its UDID when several are running.
set -eu
cd "$(dirname "$0")/../../.."
device=${1:-booted}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
app="$out/MarkedReturn.app"
mkdir "$app"
python3 - "$app/Info.plist" <<'PY'
import plistlib
import sys
with open(sys.argv[1], "wb") as plist:
    plistlib.dump({
        "CFBundleIdentifier": "test.graffitty.marked-return",
        "CFBundleExecutable": "MarkedReturn",
        "CFBundleName": "MarkedReturn",
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": "1",
        "MinimumOSVersion": "16.0",
        "UIDeviceFamily": [1],
    }, plist)
PY
arch=$(uname -m)
xcrun --sdk iphonesimulator clang -target "$arch-apple-ios16.0-simulator" \
    -isysroot "$(xcrun --sdk iphonesimulator --show-sdk-path)" -fobjc-arc \
    -framework UIKit -framework CoreGraphics -framework Foundation \
    tests/platform/ios/marked_return.m frontends/godot/extension/src/ios_text_editor.m \
    -o "$app/MarkedReturn"
codesign -s - "$app"
xcrun simctl install "$device" "$app"
xcrun simctl launch --console "$device" test.graffitty.marked-return >"$out/result" 2>&1
cat "$out/result"
grep -q '^PASS marked Done' "$out/result"
