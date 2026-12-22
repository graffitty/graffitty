#!/usr/bin/env bash
# Run an isolated X11/Fcitx5 candidate-selection test with the GPUI binary as argument.
set -euo pipefail
binary=$(realpath "${1:?Pass the path to graffitty-gpui with gft beside it}")
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
export fixture binary
export XDG_CONFIG_HOME="$fixture/config" XDG_RUNTIME_DIR="$fixture/runtime"
export LANG=C.UTF-8 LC_ALL=C.UTF-8 XMODIFIERS=@im=fcitx
install -d -m700 "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/fcitx5"

cat >"$XDG_CONFIG_HOME/fcitx5/profile" <<'PROFILE'
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=hangul

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=hangul
Layout=

[GroupOrder]
0=Default
PROFILE

cat >"$fixture/reader" <<'READER'
#!/bin/sh
printf '%s\n' "$$" >"$fixture/status"
while IFS= read -r line; do
    printf '%s\n' "$line" >>"$fixture/received"
done
READER
chmod 700 "$fixture/reader"
printf '韓\n漢\n' >"$fixture/expected"

xvfb-run -a -s '-screen 0 1600x1000x24' dbus-run-session -- bash -eu <<'TEST'
fcitx5 >"$fixture/fcitx.log" 2>&1 &
daemon=$!
app=
finish() {
    result=$?
    if (( result != 0 )); then
        tail -20 "$fixture/fcitx.log" "$fixture/app.log" 2>/dev/null || true
        test ! -f "$fixture/received" || od -An -tx1 "$fixture/received"
    fi
    if [[ -s "$fixture/status" ]]; then kill "$(cat "$fixture/status")" 2>/dev/null || true; fi
    if [[ -n "$app" ]]; then kill "$app" 2>/dev/null || true; fi
    kill "$daemon" 2>/dev/null || true
}
trap finish EXIT
timeout 10 bash -c 'until xprop -root XIM_SERVERS | grep -qi fcitx; do sleep .1; done'
SHELL="$fixture/reader" "$binary" --isolated --no-config >"$fixture/app.log" 2>&1 &
app=$!
window=$(timeout 15 xdotool search --sync --onlyvisible --name 'Graffitty' | head -1)
xdotool windowfocus --sync "$window"
timeout 10 bash -c 'until test -s "$fixture/status"; do sleep .1; done'
# Allow XIM to finish negotiating the input context before activating Hangul.
sleep 1
fcitx5-remote -s hangul
fcitx5-remote -o
if [[ $(fcitx5-remote) != 2 ]]; then xdotool key ctrl+space; fi
timeout 5 bash -c 'until test "$(fcitx5-remote)" = 2; do sleep .1; done'
for candidate in 1 2; do
    xdotool key --delay 140 g k s F9
    timeout 5 xdotool search --sync --onlyvisible --name '^Fcitx5 Input Window$' >/dev/null
    xdotool key --delay 120 "$candidate" Return
    timeout 5 bash -c 'until test -f "$fixture/received" && test "$(wc -l < "$fixture/received")" -ge "$1"; do sleep .1; done' _ "$candidate"
done
diff -u "$fixture/expected" "$fixture/received"
echo 'Linux X11 Hanja selection passed. The terminal received 韓 and 漢.'
TEST
