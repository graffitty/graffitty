"""Check native macOS tab text and idle title redraws with an owned GPUI window.

Run with Pillow and Screen Recording access after building debug gft and graffitty-gpui.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from PIL import Image, ImageChops
from graph_wire_colors import PrivateServer, ROOT, WINDOW_ID

# Run each rename from inside the fixture's PTY so the CLI has an unambiguous target.
SHELL = """#!/bin/sh
while :; do
    if test -f "$CAPTION_DIR/rename"; then
        "$GRAFFITTY_BIN" tab rename "$(cat "$CAPTION_DIR/rename")" > "$CAPTION_DIR/reply" 2>&1 || exit 1
        mv "$CAPTION_DIR/rename" "$CAPTION_DIR/done"
    fi
    sleep .05
done
"""


def wait_for(read, description, app):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if app.poll() is not None:
            raise RuntimeError(f"GPUI exited while waiting for {description}")
        result = read()
        if result:
            return result
        time.sleep(.15)
    raise RuntimeError(f"Timed out waiting for {description}")


def check(directory, binary):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "CODEX_", "AGA_"))}
    env.update({f"XDG_{k}_HOME": str(directory / k.lower()) for k in ("CONFIG", "STATE", "CACHE", "DATA")})
    env.update(HOME=str(directory), CAPTION_DIR=str(directory))
    source = directory / "id.swift"
    source.write_text(WINDOW_ID)
    helper = directory / "id"
    subprocess.run(["swiftc", source, "-o", helper], check=True)
    shell = directory / "fixture"
    shell.write_text(SHELL)
    shell.chmod(0o700)
    with PrivateServer(env, directory, str(shell)):
        app = subprocess.Popen([binary, "--no-config"], env=env)
        try:
            window_id = wait_for(lambda: subprocess.check_output([helper, str(app.pid)], text=True).split(),
                                 "fixture window", app)[0]

            def rename(title):
                done = directory / "done"
                done.unlink(missing_ok=True)
                pending = directory / "pending"
                pending.write_text(title)
                pending.rename(directory / "rename")
                wait_for(done.exists, "rename acknowledgement", app)

            def capture():
                path = directory / "window.png"
                subprocess.run(["screencapture", "-x", "-o", "-l", window_id, path], check=True)
                with Image.open(path) as frame:
                    # First wide tab, between the macOS window controls and its close button.
                    return frame.convert("RGB").crop((frame.width // 10, 0, frame.width // 4, frame.height // 19))

            rename("MMMM")
            time.sleep(1)
            plain = capture()
            rename("MMMM 😀")

            def painted():
                mixed = capture()
                gold = [(x, y) for y in range(mixed.height) for x in range(mixed.width)
                        if (p := mixed.getpixel((x, y)))[0] > 170 and p[0] - p[2] > 100 and p[1] > 80]
                if not gold:
                    return False
                # The emoji follows the same letters in both frames. Compare their ink
                # inside the emoji's vertical band, excluding the neighboring sprite.
                box = (0, min(y for _, y in gold), min(x for x, _ in gold) - 2, max(y for _, y in gold) + 1)
                letters = mixed.crop(box)
                assert any(min(pixel) > 225 for _, pixel in letters.getcolors(letters.width * letters.height)), "Missing caption text"
                assert ImageChops.difference(plain.crop(box), letters).getbbox() is None, "Adding emoji repainted the letters differently"
                return True

            wait_for(painted, "color emoji in the renamed tab", app)
        finally:
            app.terminate()
            app.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", action="store_true", help="exercise the optimized frontend")
    args = parser.parse_args()
    profile = "release" if args.release else "debug"
    with tempfile.TemporaryDirectory(prefix="gft-caption-", dir="/tmp") as root:
        check(Path(root), ROOT / "target" / profile / "graffitty-gpui")
    print("Tab text, color emoji, and idle rename capture passed.")
