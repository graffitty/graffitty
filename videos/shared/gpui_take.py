"""Film the real app with scripted mouse and keys, without showing a window.

`Take` is an end-to-end test (`tests/gpui/e2e/harness.py`) that also films:

    with Take("demo", folder) as take:
        ...                               # Prepare off camera.
        take.film("intro", "Intro: open a tab")
        take.write("ls ")                 # Typed at a person's pace.
        take.hold(1.4)                    # Seconds of the finished video.
        take.cut()

It writes `footage.mp4` (60 fps AV1), `capture.json` and `demo.json`.

While filming, input and the app's animation clock both run `Take.slow` times slower
than the video, so a Mac can draw all 60 pictures of a second. The video plays
them at their natural speed. Shells are not slowed: their output appears
sooner than it would, never later.
"""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/gpui/e2e"), str(ROOT / "tools")]
import harness  # noqa: E402
from av1 import check_encoder, encoder_args, probe_av1  # noqa: E402

FPS = 60
SLOW = 3
TIMINGS = ROOT / "videos/shared/typing/timings.json"
SAMPLES = 4  # The pointer is drawn this much larger, then reduced.


def typing_plans():
    plans = json.loads(TIMINGS.read_text(encoding="utf-8"))
    if plans["fps"] != FPS:
        raise ValueError(f"The typing schedules need a {FPS} fps video")
    return plans["phrases"]


def arrow(scale):
    """The pointer, for a picture with `scale` pixels per point."""
    points = ((0, 0), (0, 17), (4.6, 13), (7.6, 20), (10.6, 18.6), (7.6, 12), (13, 12))
    unit, size = scale * SAMPLES, (int(18 * scale), int(25 * scale))
    picture = Image.new("RGBA", (size[0] * SAMPLES, size[1] * SAMPLES))
    shape = [((x + 2) * unit, (y + 2) * unit) for x, y in points]
    ImageDraw.Draw(picture).polygon(shape, (0, 0, 0, 255), (255, 255, 255, 255), int(1.3 * unit))
    return picture.resize(size, Image.Resampling.LANCZOS)


class Camera(threading.Thread):
    """Captures the window for every video frame while a scene is filmed."""

    def __init__(self, take, path):
        super().__init__(daemon=True)
        self.take, self.path = take, path
        self.frames = self.repeated = 0
        self.filming, self.idle, self.closing = threading.Event(), threading.Event(), False
        self.idle.set()
        self.error, self.started, self.first = None, 0., 0
        self.pictures = queue.Queue(12)
        self.encoder = None

    def now(self):
        """The video frame being filmed."""
        if self.idle.is_set():
            return self.frames
        return self.first + int((time.monotonic() - self.started) * FPS / self.take.slow)

    def roll(self):
        self.started, self.first = time.monotonic(), self.frames
        self.idle.clear()
        self.filming.set()

    def cut(self):
        self.filming.clear()
        if not self.idle.wait(30):
            raise RuntimeError("The camera did not stop")
        if self.error:
            raise RuntimeError(f"Filming failed: {self.error!r}")
        return self.frames

    def write(self):
        try:
            while (item := self.pictures.get()) is not None:
                data, count = item
                for _ in range(count):
                    self.encoder.stdin.write(data)
        except Exception as error:  # noqa: BLE001 - reported by cut() and finish()
            self.error = self.error or error
            while self.pictures.get() is not None:
                pass

    def run(self):
        link, writer = self.take.connect(), None
        try:
            while not self.closing:
                if not self.filming.wait(.02):
                    continue
                while self.filming.is_set():
                    self.size, data = self.take.picture_of(link)
                    if self.encoder is None:
                        self.encoder = subprocess.Popen(
                            [check_encoder(), "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgba",
                             "-s", "%dx%d" % self.size, "-r", str(FPS), "-i", "-", *encoder_args(), str(self.path)],
                            stdin=subprocess.PIPE, stderr=(self.path.parent / "ffmpeg.log").open("w"))
                        writer = threading.Thread(target=self.write, daemon=True)
                        writer.start()
                    due = max(1, self.now() - self.frames)
                    self.pictures.put((data, due))
                    self.frames += due
                    self.repeated += due - 1
                    time.sleep(max(0, self.started + (self.frames - self.first) * self.take.slow / FPS - time.monotonic()))
                self.idle.set()
        except Exception as error:  # noqa: BLE001 - reported by cut() and finish()
            self.error = self.error or error
        finally:
            self.idle.set()
            if writer:
                self.pictures.put(None)
                writer.join()
                self.encoder.stdin.close()
                if self.encoder.wait() and not self.error:
                    self.error = RuntimeError(f"FFmpeg exited with code {self.encoder.returncode}")

    def close(self):
        self.closing = True
        self.filming.clear()
        self.join(120)


class Take(harness.Test):
    slow = SLOW  # A film that is slower to draw can raise it.

    def __init__(self, name, folder, size=(1200, 750), **setup):
        os.environ.setdefault("GRAFFITTY_AV1_CRF", "15")
        super().__init__(name, folder, video=False, **setup)
        self.points, self.scenes, self.sends = size, [], []
        self.plans, self.used = typing_plans(), {}
        self.camera, self.pointer_shown, self.extra = None, False, {}

    def launch(self, *args):
        super().launch(*args)
        self.ask("resize", width=self.points[0], height=self.points[1])
        self.wait(lambda: tuple(self.state()["size"]) == self.points, "The window has the size of the film", quiet=True)
        self.settle()
        self.arrow = arrow(self.capture().width / self.points[0])
        self.camera = Camera(self, self.folder / "footage.mp4")
        self.camera.start()

    def picture_of(self, link):
        """The size and RGBA pixels of one frame of the film."""
        reply = link.ask("capture")
        return (reply["width"], reply["height"]), self.point(reply)

    def point(self, reply):
        """A captured picture's pixels, with the pointer when the scene shows it."""
        if not self.pointer_shown:
            return reply["binary"]
        picture = harness.image(reply)
        scale = picture.width / self.points[0]
        x, y = (int((n - 2) * scale) for n in self.at)
        if 0 <= x < picture.width and 0 <= y < picture.height:
            picture.alpha_composite(self.arrow, (x, y))
        return picture.tobytes()

    # --- scenes -----------------------------------------------------------

    def film(self, name, title, pointer=False):
        """Start filming. A scene without a pointer also hovers nothing."""
        self.need(not self.messages(), f"No app message covers {name}")
        if not pointer:
            self.move(-100, -100, seconds=.01)
        self.settle()
        self.pointer_shown = pointer
        self.say(f"Scene: {name}")
        self.shot(f"{name}-start")
        self.ask("clock", speed=1 / self.slow)
        self.scenes.append({"name": name, "title": title, "start_frame": self.camera.frames})
        self.camera.roll()

    def cut(self):
        scene = self.scenes[-1]
        scene["end_frame"] = self.camera.cut()
        self.ask("clock", speed=1)
        self.shot(f"{scene['name']}-end")
        self.check(scene["end_frame"] - scene["start_frame"] > FPS, f"The scene {scene['name']} is filmed")

    def rest(self, seconds):
        """Wait for `seconds` of the video, or of real time off camera."""
        time.sleep(seconds * (self.slow if self.camera and self.camera.filming.is_set() else 1))

    hold = rest

    # --- a person's hands -------------------------------------------------

    def write(self, text):
        """Type `text` with a recorded person's rhythm. Returns each key's frame."""
        if text not in self.plans:
            raise ValueError(f"Add {text!r} to videos/shared/typing/phrases.json and run build.py")
        variants = self.plans[text]["variants"]
        turn = self.used[text] = self.used.get(text, -1) + 1
        frames = []
        for char, before in zip(text, variants[turn % len(variants)]["frames_before"], strict=True):
            self.rest(before / FPS)
            frames.append(self.camera.now())
            self.type(char)
        return frames

    def keys_slowly(self, text, gap=.18):
        for char in text:
            self.type(char)
            self.rest(gap)

    def move(self, target, y=None, seconds=.45):
        slow = self.slow if self.camera and self.camera.filming.is_set() else 1
        super().move(target, y, seconds * slow)

    def click(self, target, y=None, button="left", clicks=1):
        self.move(target, y)
        self.rest(.08)
        for n in range(1, clicks + 1):
            self.press(button, n)
            self.rest(.04)
            self.release(n)
            self.rest(.04)

    # --- the result -------------------------------------------------------

    def finish(self, error):
        super().finish(error)
        if not self.camera:
            return
        self.camera.close()
        if self.camera.error:
            self.check(False, f"Filming failed: {self.camera.error!r}")
        frames = self.camera.frames
        if self.passed and frames:
            _, stream = probe_av1(self.folder / "footage.mp4")
            self.check(int(stream["nb_read_frames"]) == frames, f"The video holds every filmed frame ({frames})")
        self.save("capture.json", {
            "frames": frames, "repeated_frames": self.camera.repeated, "fps": FPS, "slow_clock": self.slow,
            "failures": [text for ok, text in self.checks if not ok], **self.extra})
        size = getattr(self.camera, "size", (0, 0))
        self.save("demo.json", {"scenes": self.scenes, "sends": self.sends, "fps": FPS, "size": size,
                                "scale": size[0] / self.points[0]})

    def save(self, name, value):
        (self.folder / name).write_text(json.dumps(value, indent=2) + "\n")
