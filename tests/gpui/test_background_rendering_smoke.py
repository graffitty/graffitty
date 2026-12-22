"""Verify hidden-display GPU pixel updates and PTY rendering without desktop focus.

    GRAFFITTY_TEST_GPUI=target/release/graffitty-gpui \
    GRAFFITTY_TEST_SERVER=target/release/gft \
    python3 tests/gpui/test_background_rendering_smoke.py

Runs the production `graffitty-gpui` binary on a hidden virtual display via
`screen_checks.py` and `screen_hook.m`, reading back actual Metal drawable
frames (`snapgpu-`) while asserting that the app never activates or takes key
window focus.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks  # noqa: E402
from screen_checks import App, HiddenDisplay, PrivateClient, PrivateServer, Server  # noqa: E402


def _snap_gpu(app: App, tag: str, timeout: float = 5.0) -> tuple[Path, dict]:
    path = app.dir / f"{tag}.png"
    path.unlink(missing_ok=True)
    reply = app.send("snapgpu-" + tag)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.exists() and path.stat().st_size > 0:
            time.sleep(0.05)
            return path, reply
        time.sleep(0.02)
    raise TimeoutError(f"No Metal GPU frame captured for {tag}")


def _center_mean_rgb(path: Path) -> tuple[float, float, float]:
    from PIL import Image

    with Image.open(path) as image:
        rgb = image.convert("RGB")
        w, h = rgb.size
        crop = rgb.crop((int(w * 0.40), int(h * 0.45), int(w * 0.60), int(h * 0.65)))
        pixels = list(crop.getdata())
    count = len(pixels)
    return (
        sum(p[0] for p in pixels) / count,
        sum(p[1] for p in pixels) / count,
        sum(p[2] for p in pixels) / count,
    )


def _matches_channel(rgb: tuple[float, float, float], expected: tuple[int, int, int]) -> bool:
    for actual, target in zip(rgb, expected):
        if target > 128 and actual < 180.0:
            return False
        if target == 0 and actual > 80.0:
            return False
    return True


@unittest.skipUnless(
    sys.platform == "darwin"
    and os.getenv("GRAFFITTY_TEST_GPUI")
    and os.getenv("GRAFFITTY_TEST_SERVER")
    and shutil.which("xcrun"),
    "set GRAFFITTY_TEST_GPUI and GRAFFITTY_TEST_SERVER on macOS for hidden GPU background rendering smoke",
)
class BackgroundRenderingSmokeTests(unittest.TestCase):
    def test_hidden_window_updates_pixels_and_pty_without_focus(self):
        from PIL import Image, ImageChops

        binary = Path(os.environ["GRAFFITTY_TEST_GPUI"]).expanduser().resolve(strict=True)
        before_layout = screen_checks.live_layout_hash()
        preexisting_display = bool(os.environ.get("GRAFFITTY_SCREEN_DISPLAY"))

        with tempfile.TemporaryDirectory(prefix="gft-bg-render-", dir="/tmp") as tmp:
            evidence = Path(tmp).resolve()
            HiddenDisplay.start(evidence)
            try:
                self.assertIsNotNone(
                    HiddenDisplay.id,
                    "Background rendering smoke requires a hidden virtual display (unset GRAFFITTY_VISIBLE_CHECKS)",
                )
                hook = evidence / "screen_hook.dylib"
                subprocess.run(
                    [
                        "xcrun",
                        "clang",
                        "-dynamiclib",
                        "-fobjc-arc",
                        "-framework",
                        "AppKit",
                        "-framework",
                        "QuartzCore",
                        "-framework",
                        "Metal",
                        str(Path(__file__).with_name("screen_hook.m")),
                        "-o",
                        str(hook),
                    ],
                    check=True,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )

                env = screen_checks.isolated_env(evidence)
                with PrivateServer(env, evidence, "/bin/sh") as private:
                    bootstrap = PrivateClient(
                        json.loads(private.descriptor.read_text())["local"], "Alpha", timeout=30
                    )
                    bootstrap.socket.close()
                    server = Server(private)
                    server.set_area()
                    app = App("gpui", [str(binary), "--workspace=Alpha"], env, hook, evidence, server)
                    try:
                        time.sleep(2.0)
                        placement = app.place()
                        self.assertFalse(placement["active"], "Background app unexpectedly activated")
                        self.assertFalse(placement["key"], "Background window unexpectedly became key")

                        previous_image = None
                        for tag, rgb in (
                            ("red-1", (255, 0, 0)),
                            ("blue", (0, 0, 255)),
                            ("green", (0, 255, 0)),
                            ("red-2", (255, 0, 0)),
                        ):
                            r, g, b = rgb
                            server.type(f"printf '\\033[48;2;{r};{g};{b}m\\033[2J\\033[H'")
                            deadline = time.monotonic() + 5.0
                            matched_path = None
                            last_mean = None
                            attempt = 0
                            while time.monotonic() < deadline:
                                attempt += 1
                                frame_path, reply = _snap_gpu(app, f"{tag}-{attempt}")
                                self.assertFalse(reply["active"], f"App activated during {tag}")
                                self.assertFalse(reply["key"], f"Window became key during {tag}")
                                last_mean = _center_mean_rgb(frame_path)
                                if _matches_channel(last_mean, rgb):
                                    matched_path = frame_path
                                    break
                                time.sleep(0.15)
                            self.assertIsNotNone(
                                matched_path,
                                f"Hidden Metal framebuffer stayed stale for {tag}: expected {rgb}, got {last_mean}",
                            )
                            with Image.open(matched_path) as opened:
                                current_image = opened.convert("RGB")
                            if previous_image is not None:
                                self.assertIsNotNone(
                                    ImageChops.difference(previous_image, current_image).getbbox(),
                                    f"Consecutive frame {tag} had identical pixels to previous frame",
                                )
                            previous_image = current_image

                        server.type("printf '\\033[0m\\033[2J\\033[H'")
                        time.sleep(0.4)
                        before_path, before_reply = _snap_gpu(app, "pty-before")
                        self.assertFalse(before_reply["active"])
                        self.assertFalse(before_reply["key"])
                        with Image.open(before_path) as opened:
                            before_img = opened.convert("RGB")

                        server.type("printf 'BACKGROUND_RENDER_MARKER\\n'")
                        marker_deadline = time.monotonic() + 5.0
                        screen_text = ""
                        while time.monotonic() < marker_deadline:
                            screen_text = server.screen()
                            if "BACKGROUND_RENDER_MARKER" in screen_text:
                                break
                            time.sleep(0.1)
                        self.assertIn(
                            "BACKGROUND_RENDER_MARKER",
                            screen_text,
                            "Terminal output did not arrive without desktop focus",
                        )

                        diff_deadline = time.monotonic() + 3.0
                        changed = False
                        attempt = 0
                        while time.monotonic() < diff_deadline:
                            attempt += 1
                            after_path, after_reply = _snap_gpu(app, f"pty-after-{attempt}")
                            self.assertFalse(after_reply["active"])
                            self.assertFalse(after_reply["key"])
                            with Image.open(after_path) as opened:
                                after_img = opened.convert("RGB")
                            if ImageChops.difference(before_img, after_img).getbbox() is not None:
                                changed = True
                                break
                            time.sleep(0.15)
                        self.assertTrue(
                            changed,
                            "Terminal output did not change captured window pixels",
                        )

                        # Verify consecutive GPU frame capture resumes without stalling.
                        server.type("printf '\\033[48;2;0;0;255m\\033[2J\\033[H'")
                        resumed = []
                        for index in range(2):
                            frame_path, reply = _snap_gpu(app, f"resume-{index}")
                            self.assertFalse(reply["active"])
                            self.assertFalse(reply["key"])
                            self.assertGreater(frame_path.stat().st_size, 0)
                            resumed.append(frame_path)
                        self.assertGreaterEqual(len(resumed), 2)
                    finally:
                        app.close()
            finally:
                if not preexisting_display:
                    HiddenDisplay.stop()
                self.assertEqual(
                    screen_checks.live_layout_hash(),
                    before_layout,
                    f"{screen_checks.LIVE_LAYOUT} changed during background rendering smoke",
                )

    def test_hidden_window_resizes_across_aspect_ratios_without_focus(self):
        """Mirror Godot `inactive_window_resize_smoke.gd` on the hidden display:
        resize across wide, tall-narrow, and short-wide aspect ratios without
        activating or taking key focus, verifying both GPU drawable axes and PTY
        grid reflow cleanly at each size."""
        from PIL import Image

        binary = Path(os.environ["GRAFFITTY_TEST_GPUI"]).expanduser().resolve(strict=True)
        before_layout = screen_checks.live_layout_hash()
        preexisting_display = bool(os.environ.get("GRAFFITTY_SCREEN_DISPLAY"))

        with tempfile.TemporaryDirectory(prefix="gft-bg-resize-", dir="/tmp") as tmp:
            evidence = Path(tmp).resolve()
            HiddenDisplay.start(evidence)
            try:
                self.assertIsNotNone(
                    HiddenDisplay.id,
                    "Background resize smoke requires a hidden virtual display (unset GRAFFITTY_VISIBLE_CHECKS)",
                )
                hook = evidence / "screen_hook.dylib"
                subprocess.run(
                    [
                        "xcrun",
                        "clang",
                        "-dynamiclib",
                        "-fobjc-arc",
                        "-framework",
                        "AppKit",
                        "-framework",
                        "QuartzCore",
                        "-framework",
                        "Metal",
                        str(Path(__file__).with_name("screen_hook.m")),
                        "-o",
                        str(hook),
                    ],
                    check=True,
                    capture_output=True,
                    text=True,
                    timeout=60,
                )

                env = screen_checks.isolated_env(evidence)
                with PrivateServer(env, evidence, "/bin/sh") as private:
                    bootstrap = PrivateClient(
                        json.loads(private.descriptor.read_text())["local"], "Alpha", timeout=30
                    )
                    bootstrap.socket.close()
                    server = Server(private)
                    server.set_area()
                    app = App("gpui", [str(binary), "--workspace=Alpha"], env, hook, evidence, server)
                    try:
                        time.sleep(2.0)
                        placement = app.place()
                        self.assertFalse(placement["active"], "Background app unexpectedly activated")
                        self.assertFalse(placement["key"], "Background window unexpectedly became key")
                        baseline_backing = float(placement["backing"][0])
                        self.assertGreater(baseline_backing, 0.0, "Initial display backing scale must be positive")

                        observed_grids = []
                        # Distinct aspect ratios fitting inside the 1280x800 hidden virtual display
                        # at offset (100, 100): wide (~1.74), tall-narrow (~0.81), short-wide (~2.38).
                        for tag, (w, h), rgb in (
                            ("wide", (1080, 620), (255, 0, 0)),
                            ("narrow", (500, 620), (0, 255, 0)),
                            ("short", (1000, 420), (0, 0, 255)),
                        ):
                            reply = app.send(f"size-{w},{h}")
                            self.assertFalse(reply["active"], f"App activated on resize to {w}x{h}")
                            self.assertFalse(reply["key"], f"Window became key on resize to {w}x{h}")
                            time.sleep(0.4)

                            info = app.send("noop")
                            self.assertFalse(info["active"])
                            self.assertFalse(info["key"])
                            _, _, fw, fh = screen_checks.rect(info["frame"])
                            self.assertAlmostEqual(fw, w, delta=2.0, msg=f"width mismatch for {tag}")
                            self.assertAlmostEqual(fh, h, delta=2.0, msg=f"height mismatch for {tag}")
                            backing = float(info["backing"][0])
                            screen_backing = float(info["backing"][1])
                            self.assertAlmostEqual(
                                backing,
                                baseline_backing,
                                delta=1e-4,
                                msg=f"Display scale drifted at {tag} ({w}x{h}): {backing} vs {baseline_backing}",
                            )
                            self.assertAlmostEqual(
                                screen_backing,
                                baseline_backing,
                                delta=1e-4,
                                msg=f"Screen backing scale drifted at {tag} ({w}x{h}): {screen_backing} vs {baseline_backing}",
                            )

                            r, g, b = rgb
                            server.type(f"printf '\\033[48;2;{r};{g};{b}m\\033[2J\\033[H'")
                            deadline = time.monotonic() + 5.0
                            matched_size = None
                            last_mean = None
                            attempt = 0
                            while time.monotonic() < deadline:
                                attempt += 1
                                frame_path, snap_reply = _snap_gpu(app, f"resize-{tag}-{attempt}")
                                self.assertFalse(snap_reply["active"], f"App activated during {tag}")
                                self.assertFalse(snap_reply["key"], f"Window became key during {tag}")
                                with Image.open(frame_path) as opened:
                                    img_w, img_h = opened.size
                                last_mean = _center_mean_rgb(frame_path)
                                if (
                                    abs(img_w - round(w * backing)) <= 4
                                    and abs(img_h - round(h * backing)) <= 4
                                    and _matches_channel(last_mean, rgb)
                                ):
                                    matched_size = (img_w, img_h)
                                    break
                                time.sleep(0.15)
                            self.assertIsNotNone(
                                matched_size,
                                f"Inactive resize {tag} ({w}x{h} @ {backing}x) did not update GPU drawable and pixels: last_mean={last_mean}",
                            )
                            pane = server.topology()["panes"][0]
                            observed_grids.append((pane["columns"], pane["rows"]))

                        wide_grid, narrow_grid, short_grid = observed_grids
                        self.assertLess(
                            narrow_grid[0],
                            wide_grid[0],
                            f"Narrow resize must shrink PTY columns: {observed_grids}",
                        )
                        self.assertGreater(
                            short_grid[0],
                            narrow_grid[0],
                            f"Wide resize must grow PTY columns: {observed_grids}",
                        )
                        self.assertLess(
                            short_grid[1],
                            wide_grid[1],
                            f"Short resize must shrink PTY rows: {observed_grids}",
                        )
                    finally:
                        app.close()
            finally:
                if not preexisting_display:
                    HiddenDisplay.stop()
                self.assertEqual(
                    screen_checks.live_layout_hash(),
                    before_layout,
                    f"{screen_checks.LIVE_LAYOUT} changed during background resize smoke",
                )


if __name__ == "__main__":
    unittest.main()
