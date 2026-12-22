"""Verify tiled releases on every presented Metal drawable, with real owner replies."""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer


def entries(path):
    if not path.exists():
        return []
    # A reader may reach the file during the final write.
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1]]


def trial(directory, library, delay):
    directory.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
    env.update({f"XDG_{k}_HOME": str(directory / k.lower()) for k in ("CONFIG", "CACHE", "DATA", "STATE")})
    with PrivateServer(env, directory, "/bin/sh") as owner, (directory / "app.log").open("w") as log:
        app = subprocess.Popen([ROOT/"target/debug/graffitty-gpui", "--no-config", "--visual-fixture", "--test-pane-drop"],
                               env=dict(env, DYLD_INSERT_LIBRARIES=str(library), GRAFFITTY_TEST_SAME_FRAME="1",
                                        GRAFFITTY_TEST_DROP_FRAMES=str(directory)), stdout=log, stderr=log)

        def wait(check):
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline and app.poll() is None:
                result = check(entries(directory / "frames.jsonl"))
                if result:
                    return result
                time.sleep(.003)
            raise RuntimeError(f"Missing {check.__name__}. Inspect {directory}")

        stopped = False
        try:
            def original(events):
                return next((e for e in events if e.get("phase") == 0), None)
            initial = wait(original)
            old, destination = initial["bounds"]
            assert old[0] < destination[0] and old[1] == destination[1]
            (directory / "drag").touch()

            def dragging(events):
                return any(e.get("phase") == 1 and e["bounds"][0][0] > old[0] for e in events)
            wait(dragging)
            if delay:
                # Pause only this fixture's private owner so neither a state broadcast
                # nor a request reply can reach GPUI while the release is pending.
                owner.process.send_signal(signal.SIGSTOP)
                os.waitpid(owner.process.pid, os.WUNTRACED)
                stopped = True
            (directory / "release").touch()

            def released(events):
                return next((e["release"] for e in events if "release" in e), None)
            release = wait(released)
            if stopped:
                time.sleep(max(0, release + delay/1000 - time.monotonic()))
                owner.process.send_signal(signal.SIGCONT)
                stopped = False

            def settled(events):
                return sum(e.get("phase") == 0 and e["submitted"] >= release
                           and abs(e["bounds"][0][0]-destination[0]) <= 2 for e in events) >= 4
            wait(settled)
            (directory / "finish").touch()
            assert app.wait(timeout=10) == 0, f"Owner confirmation failed: {directory/'app.log'}"
        finally:
            if stopped:
                owner.process.send_signal(signal.SIGCONT)
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=5)
    frames = sorted((f for f in entries(directory/"frames.jsonl") if "frame" in f), key=lambda f:f["presented"])
    last_drag = max(i for i,f in enumerate(frames) if f["phase"] == 1)
    after = frames[last_drag+1:]
    assert len(after) >= 4 and after[0]["submitted"] >= release
    assert all(f["phase"] in (0,2) for f in after)
    assert all(b["frame"] == a["frame"]+1 for a,b in zip(frames[last_drag:], after)), "Missing drawable"
    pending = [f for f in after if f["phase"] == 2]
    first_ack = next(f for f in after if f["phase"] == 0)
    old_frames = sum(abs(f["bounds"][0][0]-old[0]) <= 2 for f in after)
    # An odd-pixel division can give the two panes different widths.
    for f in after:
        for measured, slot in zip(f["bounds"], (destination,old)):
            assert max(abs(a-b) for a,b in zip(measured,slot)) <= 2, f"Pane jumped: {f}"
    if delay:
        assert len(pending) >= 3 and first_ack["submitted"]-release >= delay/1000
    report = {"delay_ms":delay, "frames_after_release":len(after), "pending_frames":len(pending),
              "release_to_confirmed_draw_ms":round((first_ack["submitted"]-release)*1000,1),
              "old_slot_frames":old_frames, "physical_bounds_from_last_drag":frames[last_drag:]}
    (directory/"result.json").write_text(json.dumps(report,indent=2)+"\n")
    print({k:v for k,v in report.items() if k != "physical_bounds_from_last_drag"}, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    directory = parser.parse_args().evidence.resolve()
    directory.mkdir(parents=True)
    library = directory/"capture.dylib"
    subprocess.run(["xcrun","clang","-O2","-dynamiclib","-fobjc-arc","-framework","AppKit",
                    "-framework","Metal","-framework","QuartzCore",Path(__file__).with_suffix(".m"),"-o",library],check=True)
    for delay in (200,0):
        trial(directory/str(delay),library,delay)
