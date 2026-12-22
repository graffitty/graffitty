#!/bin/bash
# Build a drag installer from the same signed app used by the update archive.
set -euo pipefail
app=$(cd "${1:?Pass Graffitty.app and an output DMG path}" && pwd -P)
out=${2:?Supply an output DMG path}
here=$(cd "$(dirname "$0")" && pwd -P)
: "${GRAFFITTY_MACOS_SIGN_IDENTITY:?Set the Developer ID Application identity}"
[[ ${app##*/} == Graffitty.app && $out == *.dmg && ! -e "$out" ]] || {
  echo 'Expected Graffitty.app and a new .dmg path' >&2
  exit 1
}
codesign --verify --deep --strict -R='identifier "com.graffitty.app"' "$app"
codesign --verify --strict -R='identifier "com.graffitty.app.gft"' "$app/Contents/Resources/graffitty/tools/gft"
mkdir -p "$(dirname "$out")"
uvx dmgbuild==2.0.0 -s "$here/dmg-settings.py" -D app="$app" Graffitty "$out"
codesign --timestamp --sign "$GRAFFITTY_MACOS_SIGN_IDENTITY" "$out"
codesign --verify --strict "$out"
hdiutil verify "$out"
# Verify the copy a tester receives, including any metadata Finder adds.
work=$(mktemp -d)
mkdir "$work/image"
hdiutil attach -readonly -nobrowse -mountpoint "$work/image" "$out"
trap 'hdiutil detach "$work/image" && rm -rf "$work"' EXIT
[[ $(readlink "$work/image/Applications") == /Applications ]]
ditto "$work/image/Graffitty.app" "$work/Graffitty.app"
codesign --verify --deep --strict "$work/Graffitty.app"
