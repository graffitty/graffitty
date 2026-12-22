"""Check that the first Korean marked text zooms the GPUI typing pane (macOS).

Run (release binaries only):

    python3 tests/gpui/marked_zoom.py --evidence /tmp/gft-marked-zoom-1 --float-test-window

What it does, on its own private server and HOME:

1. Starts `graffitty-gpui` with screen_hook.m, which never takes focus
   (GRAFFITTY_SCREEN_BACKGROUND=1) and sends input to this app's window only.
2. Splits the pane (NewPaneRight, through the app's own command line): a
   single pane filling the view never zooms. Focuses the left pane.
3. Hands `ㅎ` to the window's first responder as the input method would
   (`setMarkedText:`), with no key event, then cancels it. Nothing is committed.
4. Compares GPU frames: idle pair (noise), before/after the mark (the check),
   and before/after a committed key `a` (control: proves zoom is measurable).
5. Repeats on a fresh server and app with `pane_zoom` disabled. The typing
   camera also moves on a mark, so only the difference between runs is the
   pane zoom.

Exit 0: zoom seen. Exit 1: no zoom. Exit 2: the run cannot be judged.

Window safety (no virtual display): the window shows on the main display.
AeroSpace would tile it among the user's windows, so the run refuses while
AeroSpace runs unless `--float-test-window` floats this PID's window only
(tests/support/e2e_macos_windows.py). That window still tiles for a moment
before it floats. `--hidden-display` uses virtual_display.m instead.
"""
import argparse
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks as checks  # noqa: E402
from screen_checks import ROOT, App, HiddenDisplay, PrivateClient, PrivateServer, Server, isolated_env  # noqa: E402

sys.path.insert(0, str(ROOT / "tests/support"))

MARK = "ㅎ"
# A pixel counts as changed when a channel moves more than this.
THRESHOLD = 24
# The zoom moves the whole pane of `seq` output; noise is the cursor and preedit.
ZOOM_FRACTION = 0.03
NOISE_FRACTION = 0.005


def changed_fraction(before, after, threshold=THRESHOLD):
    """Share of pixels whose largest channel difference exceeds `threshold`."""
    from PIL import Image, ImageChops
    a, b = (Image.open(p).convert("RGB") for p in (before, after))
    if a.size != b.size:
        return 1.
    channels = ImageChops.difference(a, b).split()
    peak = ImageChops.lighter(ImageChops.lighter(channels[0], channels[1]), channels[2])
    histogram = peak.histogram()
    return sum(histogram[threshold + 1:]) / (a.size[0] * a.size[1])


def judge(on, off):
    """`zoom`, `no-zoom`, or `invalid: reason` from the pane-zoom-on and -off runs.

    Each run has the changed_fraction values `idle`, `marked` and `control`,
    and the flags `delivered` and `shell_clean`."""
    for name, run in (("on", on), ("off", off)):
        if not run["delivered"]:
            return f"invalid: {name}: the first responder did not accept marked text"
        if run["idle"] >= NOISE_FRACTION:
            return f"invalid: {name}: idle frames changed {run['idle']:.4f}"
        if not run["shell_clean"]:
            return f"invalid: {name}: the cancelled composition reached the shell"
    if on["control"] < ZOOM_FRACTION:
        return f"invalid: the committed-key control changed only {on['control']:.4f}"
    if on["control"] - off["control"] < ZOOM_FRACTION / 2:
        return "invalid: disabling pane_zoom did not change the committed-key control"
    return "zoom" if on["marked"] - off["marked"] >= ZOOM_FRACTION / 2 else "no-zoom"


def window_managers():
    out = subprocess.run(["pgrep", "-x", "AeroSpace"], capture_output=True, text=True).stdout
    return ["AeroSpace"] if out.strip() else []


class Frames:
    def __init__(self, app):
        self.app, self.count = app, 0

    def snap(self, tag, timeout=4.):
        """The next presented GPU frame of the app's window, as TAG.png."""
        path = self.app.dir / f"{tag}.png"
        self.app.send("snapgpu-" + tag)
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if path.exists() and path.stat().st_size:
                time.sleep(.05)
                return path
            time.sleep(.02)
        raise checks.Invalid(f"no GPU frame for {tag}")


def place(app, float_window):
    info = app.send("start", timeout=30)
    if float_window:
        from e2e_macos_windows import float_test_windows
        info["float"] = float_test_windows(app.process.pid, app.process)
    for attempt in range(10):
        app.send("place")
        time.sleep(1.2)
        info = dict(info, **app.send("noop"))
        # Any readable pane will do; the zoom check needs no exact grid.
        pane = app.server.topology()["panes"][0]
        if checks.placed_frame(info) == (100., 100., 860., 540.) and pane["columns"] >= 40 and pane["rows"] >= 10:
            info.update(attempts=attempt + 1, window_pane=[pane["columns"], pane["rows"]])
            return info
    raise checks.Invalid(f"window not placed: {info}")


def run(evidence, gpui, float_window, pane_zoom):
    env = isolated_env(evidence)
    if not pane_zoom:
        config = evidence / "config/graffitty/client.toml"
        config.write_text(config.read_text() + '[effects]\ndisabled=["pane_zoom"]\n')
    env.update(GRAFFITTY_TEST_IME_TRACE="1")
    if not HiddenDisplay.id:
        env["GRAFFITTY_SCREEN_BACKGROUND"] = "1"
    hook = evidence / "screen_hook.dylib"
    subprocess.run(["xcrun", "clang", "-dynamiclib", "-fobjc-arc", "-framework", "AppKit",
                    "-framework", "QuartzCore", "-framework", "Metal",
                    str(Path(__file__).with_name("screen_hook.m")), "-o", str(hook)], check=True)
    with PrivateServer(env, evidence, "/bin/sh") as private:
        bootstrap = PrivateClient(json.loads(private.descriptor.read_text())["local"], "Alpha", timeout=30)
        bootstrap.socket.close()
        server = Server(private)
        server.set_area()
        app = App("gpui", [str(gpui), "--workspace=Alpha"], env, hook, evidence / "app", server)
        try:
            time.sleep(2)
            placement = place(app, float_window)
            server.type('PS1="p> "; clear; seq 1 200')
            time.sleep(1.5)
            # A pane filling the window has no room to zoom: split it, as the
            # GPUI smoke does, through this app's own command line.
            for step in ("prefix", "colon", "text-NewPaneRight", "enter"):
                app.send(step)
                time.sleep(.15)
            time.sleep(2)
            panes = server.topology()["panes"]
            if len(panes) != 2:
                raise checks.Invalid(f"expected two panes, got {len(panes)}")
            app.send("click-200,270")  # Back to t1, the left pane with output.
            time.sleep(4)  # Any startup camera or pane motion settles.
            frames = Frames(app)
            idle_a = frames.snap("idle-a")
            time.sleep(.3)
            idle_b = frames.snap("idle-b")
            before = frames.snap("before-mark")
            reply = app.send("mark-" + MARK)
            time.sleep(.6)  # The zoom rises over 0.8 s.
            marked = frames.snap("marked")
            app.send("mark-")  # Cancel: nothing reaches the shell.
            time.sleep(5)  # Idle 1.5 s, then 2.5 s back to rest.
            lines = [line for line in server.screen().splitlines() if line.strip()]
            shell_clean = bool(lines) and MARK not in "".join(lines[-2:])
            control_before = frames.snap("before-key")
            app.send("text-a")
            time.sleep(.6)
            control_after = frames.snap("after-key")
            log = (evidence / "app" / "app.log").read_text(errors="replace")
            delivered = reply.get("marked") == 1 and f'setMarkedText "{MARK}"' in log and "handler=true" in log
            return dict(
                panes=[[p["columns"], p["rows"]] for p in server.topology()["panes"]],
                idle=changed_fraction(idle_a, idle_b),
                marked=changed_fraction(before, marked),
                control=changed_fraction(control_before, control_after),
                delivered=delivered, shell_clean=shell_clean, placement=placement,
                key_window=reply.get("key"), app_active=reply.get("active"))
        finally:
            close(app)


def close(app):
    """Stop the app even if it ignores SIGTERM."""
    try:
        app.close()
    except subprocess.TimeoutExpired:
        app.process.kill()
        app.process.wait(timeout=10)
        app.log.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path, required=True, help="New folder for frames and results")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--gft", type=Path, default=ROOT / "target/release/gft", help="Private test server binary")
    parser.add_argument("--float-test-window", action="store_true",
                        help="Float only this run's window in AeroSpace (it tiles for a moment first)")
    parser.add_argument("--hidden-display", action="store_true", help="Use a virtual test display instead")
    args = parser.parse_args()
    if sys.platform != "darwin":
        sys.exit("macOS only")
    managers = window_managers()
    if managers and not (args.float_test_window or args.hidden_display):
        sys.exit(f"Refusing: {', '.join(managers)} would tile the test window among your windows. "
                 "Pass --float-test-window or --hidden-display.")
    os.environ["GRAFFITTY_TEST_SERVER"] = str(args.gft.resolve())
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=False)
    # SIGTERM unwinds through the `finally` blocks: the app, then the server.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(2))
    if args.hidden_display:
        HiddenDisplay.start(evidence)
    layout = checks.live_layout_hash()
    float_window = args.float_test_window and not args.hidden_display
    result = {}
    try:
        for name, pane_zoom in (("on", True), ("off", False)):
            result[name] = run(evidence / name, args.gpui.resolve(), float_window, pane_zoom)
        result["verdict"] = judge(result["on"], result["off"])
    except checks.Invalid as error:
        result["verdict"] = f"invalid: {error}"
    finally:
        HiddenDisplay.stop()
    if checks.live_layout_hash() != layout:
        result["verdict"] = f"invalid: {checks.LIVE_LAYOUT} changed during the run"
    (evidence / "results.json").write_text(json.dumps(result, indent=1, ensure_ascii=False) + "\n")
    print(json.dumps(result, indent=1, ensure_ascii=False))
    sys.exit(0 if result["verdict"] == "zoom" else 1 if result["verdict"] == "no-zoom" else 2)


if __name__ == "__main__":
    main()
