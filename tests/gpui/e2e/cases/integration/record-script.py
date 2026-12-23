"""`--record-script` plays its steps and saves the pictures with a list of them.
It never overwrites a file."""
import json
import subprocess

from harness import APP
from PIL import Image

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    script = t.home / "script.json"
    script.write_text(json.dumps({"version": 1, "quit_on_finish": True, "steps": [
        {"type": "wait", "ms": 100},
        {"type": "capture_sequence", "frames": 5, "interval_ms": 20, "prefix": "seq"},
        {"type": "screenshot", "name": "end"}]}))

    def record(folder):
        return subprocess.run([str(APP), f"--e2e-socket={t.home}/record.sock", f"--record-script={script}", f"--record-output={folder}"],
                              env=t.env, cwd=t.home / "home", stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)

    t.say("Record five pictures and one more")
    out = t.home / "out"
    out.mkdir()
    done = record(out)
    t.need(done.returncode == 0, f"The app finishes by itself ({done.returncode}: {done.stderr[-300:]})")
    listed = json.loads((out / "recording.json").read_text())
    names = [f"seq-{i:06}.png" for i in range(5)] + ["end.png"]
    t.check((listed["status"], listed["steps_completed"], listed["steps_total"]) == ("ok", 3, 3), "Every step ran")
    t.check([s["image"] for s in listed["screenshots"]] == names and sorted(p.name for p in out.iterdir()) == sorted([*names, "recording.json"]), "The list names every picture, and there is nothing else")
    t.check(all(Image.open(out / s["image"]).size == (s["width"], s["height"]) for s in listed["screenshots"]), "Each has the listed size")
    times = [s["elapsed_ms"] for s in listed["screenshots"]]
    t.check(times == sorted(times) and times[0] >= 100 and times[4] - times[0] >= 80, "They were taken in order, after the wait and at the asked pace")
    (t.folder / "recorded.png").write_bytes((out / "end.png").read_bytes())
    t.shots.append("recorded.png")

    t.say("Do not overwrite")
    for name in ("end.png", "recording.json"):
        full = t.home / f"full-{name}"
        full.mkdir()
        (full / name).write_bytes(b"keep")
        done = record(full)
        t.check(done.returncode != 0 and [p.name for p in full.iterdir()] == [name] and (full / name).read_bytes() == b"keep", f"An existing {name} stops it, unchanged")
