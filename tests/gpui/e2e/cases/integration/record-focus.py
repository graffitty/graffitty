"""Cursor focus in a scripted window while the app is inactive."""
import json
import subprocess
from harness import APP, Link
from PIL import Image

SETUP = {"client": """[effects]
profile = "off"
[terminal]
cursor_color = "#ff00ff"
cursor_shape = "block"
cursor_blink = "off"
"""}


def play(t):
    folder, script, socket = t.home / "frames", t.home / "focus.json", t.home / "focus.sock"
    folder.mkdir()
    script.write_text(json.dumps({"version": 1, "quit_on_finish": True, "steps": [
        {"type": "wait", "ms": 1500},
        {"type": "action", "action": "NewPaneRight"},
        {"type": "wait", "ms": 1200},
        {"type": "screenshot", "name": "right"},
        {"type": "action", "action": "FocusLeft"},
        {"type": "wait", "ms": 1200},
        {"type": "screenshot", "name": "left"},
        {"type": "wait", "ms": 1500},
    ]}))
    with subprocess.Popen([str(APP), f"--e2e-socket={socket}", f"--record-script={script}", f"--record-output={folder}"],
                          env=t.env, cwd=t.home / "home", stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as proc:
        def connect():
            try:
                return Link(socket)
            except OSError:
                return None
        link = t.wait(connect, "The recorder opens its private connection", 30)
        link.ask("deactivate")
        t.wait(lambda: (folder / "left.png").exists() or proc.poll() is not None, "The recording finishes", 30)
        t.need((folder / "left.png").exists(), "The recording captured both panes")
        t.check(not any(w["active"] for w in link.ask("windows")["windows"]), "The app stays inactive")
        link.file.close()
        link.socket.close()
        t.need(proc.wait(30) == 0, "The recorder exits normally")

    for name, selected in (("right", 1), ("left", 0)):
        path = folder / f"{name}.png"
        (t.folder / path.name).write_bytes(path.read_bytes())
        t.shots.append(path.name)
        image = Image.open(path).convert("RGB")
        counts = [0, 0]
        for side in range(2):
            box = (side * image.width // 2, 0, (side + 1) * image.width // 2, image.height)
            counts[side] = sum(n for n, (r, g, b) in image.crop(box).getcolors(image.width * image.height)
                               if r > 220 and g < 45 and b > 220)
        t.check(counts[selected] > counts[1-selected] * 1.5 > 0, f"Only the {name} cursor fills ({counts})")
