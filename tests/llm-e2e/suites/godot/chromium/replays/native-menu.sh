#!/bin/sh
set -eu
cd "$2"
"$1" --headless --dump-gdextension-interface >/dev/null
/usr/bin/xcrun clang -dynamiclib -fobjc-arc -fblocks -framework AppKit -I . "$3" -o menu.dylib
cat > menu.gdextension <<'CONFIG'
[configuration]
entry_symbol = "menu_test_init"
compatibility_minimum = "4.7"
[libraries]
macos = "./menu.dylib"
CONFIG
