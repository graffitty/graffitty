#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow", "websocket-client"]
# ///
"""Record a UI demo from the real app, without showing a window.

    python3 tests/gpui/e2e/build.py     # Once, and after changing the app.
    uv run videos/ui-demos/recording/record.py tab-transfer --output NEW_FOLDER

The take is the finished picture: desktop, window frames, pointer, fingertips
and the phone's keyboard are drawn while filming. The film is written to
`videos/artifacts/ui-demos/`.
"""
import argparse
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path[:0] = [str(ROOT / "videos/shared"), str(ROOT / "tests/gpui/e2e/cases/integration")]
from gpui_take import Take, arrow, harness  # noqa: E402
from _windows import Desk  # noqa: E402

OUT = ROOT / "videos/artifacts/ui-demos"
QUIET = """[world]
path = "flat-2d"
[mods.status-line]
enabled = false
[effects.sheet]
typing_shape = "flat"
ripple = 0.0
[effects.camera]
drift_px = 0.0
zoom = 1.0
[effects.terminal.typing_pane_zoom]
scale = 1.0
"""
SHELL = r"""#!/bin/sh
printf '\033[2J\033[H'
if [ "$GRAFFITTY_PANE" = t1 ]; then
    printf '\033]2;Notes\007\033[38;5;114m● Notes\033[0m\n\n  README.md     saved\n  notes.md      saved\n\n'
else
    printf '\033]2;Preview\007\033[38;5;117m● Preview server\033[0m\n\n  index.html    200 OK\n  styles.css    200 OK\n\n'
fi
exec env PS1='demo ❯ ' /bin/sh -i
"""


def ease(part):
    return part * part * (3 - 2 * part)


# --- the desktop films ----------------------------------------------------


class Desktop(Take):
    """Films every window of the app on a desktop."""
    canvas = (1920, 1080)
    slow = 6  # Two windows and the desktop take longer to draw.

    def __init__(self, *args, corner, scale, **options):
        super().__init__(*args, **options)
        self.corner, self.scale = corner, scale
        self.desk = Desk(self)
        self.carrying = False  # The pointer then is where `desk.to` put it.
        self.plates = {}

    def backdrop(self):
        """A soft diagonal gradient."""
        w, h = self.canvas
        stops = (39, 48, 68), (71, 83, 101), (43, 56, 67)
        def color(x, y):
            part = 2 * (x / w * .6 + y / h * .4)
            a, b = stops[int(min(1, part))], stops[min(2, int(part) + 1)]
            return tuple(round(m + (n - m) * (part - int(min(1, part)))) for m, n in zip(a, b))
        small = Image.new("RGB", (w // 8, h // 8))
        small.putdata([color(x * 8, y * 8) for y in range(h // 8) for x in range(w // 8)])
        return small.resize(self.canvas, Image.Resampling.BICUBIC).convert("RGBA")

    def plate(self, size):
        """The shadow, corners and buttons of a window with `size` pixels."""
        if size not in self.plates:
            w, h = size
            shadow = Image.new("RGBA", (w + 160, h + 160))
            ImageDraw.Draw(shadow).rounded_rectangle((80, 92, 80 + w, 92 + h), 16, fill=(16, 21, 33, 130))
            shadow = shadow.filter(ImageFilter.GaussianBlur(26))
            ImageDraw.Draw(shadow).rounded_rectangle((79, 79, 80 + w, 80 + h), 16, fill=(110, 117, 130, 255))
            mask = Image.new("L", (w * 2, h * 2))
            ImageDraw.Draw(mask).rounded_rectangle((0, 0, w * 2 - 1, h * 2 - 1), 30, fill=255)
            k = self.scale
            lights = Image.new("RGBA", (int(80 * k) * 4, int(32 * k) * 4))
            draw = ImageDraw.Draw(lights)
            for i, color in enumerate([(236, 103, 101), (242, 202, 68), (101, 196, 102)]):
                x, y, d = (14 + 23 * i) * k * 4, 12 * k * 4, 14 * k * 4
                draw.ellipse((x, y, x + d, y + d), fill=(*color, 255))
            self.plates[size] = (shadow, mask.resize(size, Image.Resampling.LANCZOS),
                                 lights.resize((lights.width // 4, lights.height // 4), Image.Resampling.LANCZOS))
        return self.plates[size]

    def picture_of(self, link):
        if not hasattr(self, "ground"):
            self.ground, self.hand = self.backdrop(), arrow(self.scale * 1.3)
        picture = self.ground.copy()
        windows = [w for w in link.ask("windows")["windows"] if w["desktop"] and w["shown"]]
        bounds = {w["id"]: w["bounds"] for w in windows}
        origin = bounds[self.main]
        place = lambda x, y: (round(self.corner[0] + (x - origin[0]) * self.scale),
                              round(self.corner[1] + (y - origin[1]) * self.scale))
        for window in reversed(windows):  # The first is in front.
            x, y, w, h = window["bounds"]
            size = round(w * self.scale), round(h * self.scale)
            try:
                reply = link.ask("capture", window=window["id"])
            except RuntimeError as error:
                if "no window" not in str(error):
                    raise
                continue  # It closed just now.
            view = harness.image(reply).resize(size, Image.Resampling.BICUBIC, reducing_gap=1.5)
            shadow, mask, lights = self.plate(size)
            left, top = place(x, y)
            self.lay(picture, shadow, (left - 80, top - 80))
            view.alpha_composite(lights, (0, 0))
            picture.paste(view, (left, top), mask)
        if self.carrying:
            at = self.desk.point
        else:
            x, y = bounds.get(self.window or self.main, origin)[:2]
            at = x + self.at[0], y + self.at[1]
        self.lay(picture, self.hand, place(*at))
        return picture.size, picture.tobytes()

    @staticmethod
    def lay(picture, part, at):
        """Blend `part` in, which may reach past the edges."""
        x, y = at
        box = max(0, -x), max(0, -y), min(part.width, picture.width - x), min(part.height, picture.height - y)
        if box[0] < box[2] and box[1] < box[3]:
            picture.alpha_composite(part.crop(box), (max(0, x), max(0, y)))

    def prepare(self):
        self.main = self.windows()[0]["id"]
        self.open_tabs(2)
        notes, preview = self.order()
        self.wait(lambda: self.titles() == ["Notes", "Preview"], "The tabs are named")
        self.select_tab(1)
        self.settle()
        self.keys("escape")  # Ends the shortcut prefix that chose the tab.
        x, y, w, h = self.state()["area"]
        self.move((x + w * .4, y + h * .55))
        time.sleep(.5)
        return notes, preview

    def lift(self, tab):
        """Glide to a tab and press it."""
        self.hold(.6)
        self.move(self.find(f"tab-{tab}").at(.35), seconds=.6)
        self.hold(.12)
        self.press()


def tab_transfer(folder, home):
    with Desktop("tab-transfer", folder, size=(900, 560), corner=(90, 190), scale=1.05, client=QUIET, shell=script(home, SHELL)) as t:
        notes, preview = t.prepare()
        desk = t.desk
        t.film("tab-transfer", "Tab transfer", pointer=True)
        t.lift(preview)
        t.move((560, 30), seconds=.5)
        known = {t.main}
        t.move((930, -20), seconds=.8)
        t.move((950, 120), seconds=.6)
        t.need(set(desk.windows()) - known, "The tab becomes a window")
        t.hold(.25)
        t.release()
        t.wait(lambda: len(desk.titles(t.main)) == 1, "Preview leaves the first window", 15)
        other = next(iter(set(desk.windows()) - known))
        t.wait(lambda: desk.state(other)["ready"], "Its window is ready", 15)
        # From here the pointer belongs to the new window.
        ox, oy = desk.windows()[t.main][:2]
        x, y = desk.windows()[other][:2]
        t.at = t.at[0] + ox - x, t.at[1] + oy - y
        t.window = other
        t.hold(1.2)
        t.check(desk.titles(t.main) == ["Notes"] and desk.titles(other) == ["Preview"], "Each window has one tab")
        tab = desk.state(other)["tab"]
        t.move(t.find(f"tab-{tab}").at(.35), seconds=.4)
        t.press()
        desk.grip = t.at
        desk.point = desk.lifted = desk.on_screen(other, t.at)
        t.carrying = True
        t.window = t.main
        end = desk.on_screen(t.main, t.find(f"tab-slot-{notes}").at(1.6))
        t.window = other
        desk.to(end[0] + 60, end[1] + 90, 1. * t.slow)
        desk.to(*end, .6 * t.slow)
        t.hold(.5)
        t.release()
        t.wait(lambda: other not in desk.windows(), "The emptied window closes", 15)
        t.window, t.at = t.main, (end[0] - ox, end[1] - oy)
        t.carrying = False
        t.wait(lambda: t.titles() == ["Notes", "Preview"], "Preview is back in the first window", 15)
        t.hold(1.6)
        t.cut()
    return t


def tab_pane_tab(folder, home):
    with Desktop("tab-pane-tab", folder, size=(900, 560), corner=(321, 120), scale=1.42, client=QUIET, shell=script(home, SHELL)) as t:
        notes, preview = t.prepare()
        pane = t.tab_panes(preview)[0]
        t.film("tab-pane-tab", "Tab to pane and back", pointer=True)
        t.lift(preview)
        t.move(t.find(f"tab-slot-{notes}").at(.5), seconds=.7)
        t.wait(lambda: t.state()["tab"] == notes, "Notes opens under the drag", 6)
        t.hold(.5)
        x, y, w, h = t.state()["area"]
        t.move((x + w * .82, y + h * .5), seconds=.8)
        t.hold(.5)
        t.release()
        t.wait(lambda: len(t.order()) == 1 and len(t.tab_panes()) == 2, "One tab holds both panes")
        t.hold(1.3)
        t.move(t.find(f"pane-header-{pane}").at(.3), seconds=.6)
        t.hold(.15)
        t.press()
        end = t.find("new").at(1)
        t.move((end[0] + 90, end[1]), seconds=1.1)
        t.hold(.5)
        t.release()
        t.wait(lambda: t.titles() == ["Notes", "Preview"], "The pane is a tab again")
        t.check(t.state()["tab"] != notes and len(t.windows()) == 1, "It is selected, in the same window")
        t.hold(1.6)
        t.cut()
    return t


# --- the touch films ------------------------------------------------------


class Touch(Take):
    """Films the phone layout, with a mark under each fingertip."""

    def __init__(self, *args, **options):
        super().__init__(*args, args=["--touch-controls"], **options)
        self.fingers, self.keyboard = {}, None

    def mark(self, scale):
        big = Image.new("RGBA", (int(60 * scale) * 4,) * 2)
        draw, middle, unit = ImageDraw.Draw(big), big.width / 2, scale * 4
        for radius, fill, line in ((25, (38, 191, 255, 60), (140, 230, 255, 242)), (5, (255, 255, 255, 255), None)):
            draw.ellipse([middle - radius * unit, middle - radius * unit, middle + radius * unit, middle + radius * unit],
                         fill=fill, outline=line, width=int(3 * unit) if line else 0)
        return big.resize((big.width // 4,) * 2, Image.Resampling.LANCZOS)

    def picture_of(self, link):
        view = harness.image(link.ask("capture"))
        scale = view.width / self.points[0]
        if not hasattr(self, "tip"):
            self.tip = self.mark(scale)
        size = tuple(round(n * scale / 2) * 2 for n in self.points)
        picture = view
        if view.size != size:  # The keyboard covers what the app gave up.
            picture = Image.new("RGBA", size, (37, 39, 43, 255))
            picture.paste(view, (0, 0))
        if self.keyboard:
            self.keyboard.draw(picture, scale)
        for x, y in list(self.fingers.values()):
            Desktop.lay(picture, self.tip, (round(x * scale) - self.tip.width // 2, round(y * scale) - self.tip.height // 2))
        return picture.size, picture.tobytes()

    def touch(self, phase, x, y, finger=1):
        super().touch(phase, x, y, finger)
        self.fingers = {k: v for k, v in self.fingers.items() if k != finger} | ({} if phase == "ended" else {finger: (x, y)})


def rubber_band(folder, home):
    shell = script(home, "printf '\\033]2;~/cli\\007'\nTAKE='%s'; export TAKE\n%s" % (home, (HERE / "shell-demo.sh").read_text().split("\n", 1)[1]))
    with Touch("rubber-band", folder, size=(960, 540), client=QUIET + "[terminal]\nfont_size = 14\n", shell=shell) as t:
        pane = t.state()["pane"]
        t.wait(lambda: "❯" in t.text(pane)[-400:] and "git status" in t.text(pane, scrollback=True), "The shell has finished", 20)
        t.action("ScrollTop")
        t.settle()
        rows = lambda: t.state()["panes"][str(pane)]["scroll"]
        x, y, w, h = t.state()["area"]
        t.film("rubber-band", "Rubber band")
        t.hold(.6)

        def flick(start, direction):
            """A short, accelerating swipe that leaves the screen at speed."""
            at = [x + w * .75, y + h * start]
            t.touch("started", *at)
            t.hold(.08)
            begun, travel = time.monotonic(), h * .42
            seconds = .13 * t.slow
            while (part := (time.monotonic() - begun) / seconds) < 1:
                t.touch("moved", at[0], at[1] - direction * travel * part ** 1.6)
                time.sleep(1 / 120)
            t.touch("moved", at[0], at[1] - direction * travel)
            t.touch("ended", at[0], at[1] - direction * travel)
            t.hold(2.1)

        for start, direction in ((.72, 1), (.72, 1), (.25, -1), (.25, -1)):
            before = t.capture()
            flick(start, direction)
            t.check(t.changed(before, [x, y, w, h]) > .02, "The flick scrolls the terminal")
        t.hold(.4)
        t.cut()
    return t


class Keyboard:
    """A phone's keyboard, drawn below the app."""
    ROWS = ("qwertyuiop", "asdfghjkl", "⇧zxcvbnm⌫", ("?123", ",", " ", ".", "↵"))
    HEIGHT = 222

    def __init__(self, width, top):
        self.width, self.top, self.pressed, self.typed = width, top, "", ""
        self.keys, unit = {}, (width - 12) / 10
        for row, keys in enumerate(self.ROWS):
            units = [self.units(key, row) for key in keys]
            x = (width - sum(units) * unit) / 2
            for key, n in zip(keys, units):
                self.keys[key] = x + 2, top + 36 + row * 43, n * unit - 4, 38
                x += n * unit
        self.cache = {}

    @staticmethod
    def units(key, row):
        return (5 if key == " " else 1.25) if row == 3 else 1.5 if key in "⇧⌫" else 1

    def centre(self, key):
        x, y, w, h = self.keys[key]
        return x + w / 2, y + h / 2

    def draw(self, picture, scale):
        state = self.pressed, self.typed.split(" ")[-1], not self.typed
        if state not in self.cache:
            self.cache[state] = self.paint(scale, *state)
        picture.paste(self.cache[state], (0, round(self.top * scale)))

    def paint(self, scale, pressed, word, shifted):
        board = Image.new("RGBA", (round(self.width * scale), round(self.HEIGHT * scale)), (37, 39, 43, 255))
        draw = ImageDraw.Draw(board)
        font = lambda size: ImageFont.truetype("/System/Library/Fonts/Helvetica.ttc", round(size * scale))
        draw.text((board.width / 2, 18 * scale), word, (214, 217, 223), font(16), "mm")
        for key, (x, y, w, h) in self.keys.items():
            y -= self.top
            lit = key == pressed or key == "↵"
            fill = (168, 199, 250) if lit else (85, 91, 100) if key in ("⇧", "⌫", "?123") else (64, 67, 72)
            draw.rounded_rectangle([n * scale for n in (x, y, x + w, y + h)], 7 * scale, fill)
            ink, middle = ((24, 35, 51) if lit else (241, 243, 244)), ((x + w / 2) * scale, (y + h / 2) * scale)
            if key in SYMBOLS:
                draw.line([(middle[0] + a * scale, middle[1] + b * scale) for a, b in SYMBOLS[key]], ink, round(2 * scale), "curve")
            else:
                label = "English" if key == " " else key.upper() if shifted and len(key) == 1 else key
                draw.text(middle, label, ink, font(16 if len(label) > 1 else 20), "mm")
        return board


# Drawn, as the system font has no such glyphs.
SYMBOLS = {
    "⇧": [(-4, 7), (-4, 0), (-8, 0), (0, -8), (8, 0), (4, 0), (4, 7), (-4, 7)],
    "⌫": [(9, -6), (-3, -6), (-9, 0), (-3, 6), (9, 6), (9, -6)],
    "↵": [(8, -6), (8, 2), (-7, 2), (-2, -3), (-7, 2), (-2, 7)],
}


def adaptive_zoom(folder, home):
    client = QUIET[:QUIET.index("[effects.sheet]")] + "[terminal]\nfont_size = 14\n[panes]\nphysics = false\n"
    shell = script(home, f'#!/bin/sh\nenv > "{home}/$GRAFFITTY_PANE.env"\nexec "{sys.executable}" "{HERE / "agent.py"}"\n')
    side = 750
    with Touch("adaptive-zoom-demo", folder, size=(side, side), client=client.replace("[panes]\nphysics = false\n", ""), shell=shell) as t:
        env = (home / "t1.env").read_text().splitlines()  # The agent has no shell to ask.
        t.pane_env = dict(line.split("=", 1) for line in env if "=" in line)
        t.set_physics(False)
        claude = t.state()["pane"]
        t.set_tiling(True)
        t.settle(30)
        area = t.state()["area"]
        x, y, w, h = t.rect(claude)
        for left, top, wide, tall in ((-1.6, .06, 1.5, 1.), (-1.6, -1.1, 1.5, 1.), (-.05, -1.1, 1., 1.)):
            known = set(t.tab_panes())
            t.split(claude)
            t.wait(lambda: len(t.tab_panes()) == len(known) + 1, "Another agent starts", quiet=True)
            pane = next(p for p in t.tab_panes() if p not in known)
            t.place(pane, x + left * w, y + top * h, wide * w, tall * h)
        t.gft("pane", "select", "--target", harness.address(claude))
        t.wait(lambda: t.state()["pane"] == claude, "Claude is focused")
        t.action("FitToMainView")
        t.settle(30)
        t.check(len(t.tab_panes()) == 4, "Four agents share the workspace")
        zoom = lambda: t.state()["view"]["scale"]
        t.film("adaptive-zoom-demo", "Adaptive zoom")
        t.hold(.7)
        cx, cy, radius = area[0] + area[2] / 2, area[1] + area[3] / 2, 160
        shift, begun, down = (area[2] * .375, area[3] * .1), time.monotonic(), False
        while True:
            part = (time.monotonic() - begun) / t.slow
            pinch, pan = (ease(min(1, max(0, n))) for n in (part / .5, (part - .4) / .7))
            half = radius * (1 - .72 * pinch)
            at = cx + shift[0] * pan, cy + shift[1] * pan
            for finger, sign in ((1, -1), (2, 1)):
                t.touch("moved" if down else "started", at[0] + sign * half, at[1], finger)
            down = True
            if part > 1.1:
                break
            time.sleep(1 / 90)
        t.hold(.08)
        for finger, sign in ((1, -1), (2, 1)):
            t.touch("ended", at[0] + sign * half, at[1], finger)
        t.hold(.9)
        before = zoom()
        t.check(before < .6, f"The pinch reveals the other agents ({before:.2f})")
        t.keyboard = Keyboard(side, side - Keyboard.HEIGHT)
        t.ask("resize", width=side, height=side - Keyboard.HEIGHT)
        t.hold(.5)
        for char in "Review the layout and check the keyboard insets":
            key = char.lower()
            t.keyboard.pressed, t.fingers = key, {9: t.keyboard.centre(key)}
            t.type(char)
            t.hold(.05)
            t.keyboard.typed += char
            t.keyboard.pressed, t.fingers = "", {}
            t.hold(.045)
        t.wait(lambda: "keyboard insets" in t.text(claude), "The text reaches Claude", quiet=True)
        during = zoom()
        t.check(during > before * 1.4, f"Typing brings Claude closer ({before:.2f} to {during:.2f})")
        t.hold(5.)
        t.check(abs(zoom() - before) < .05, f"The view returns ({zoom():.2f})")
        t.cut()
    return t


def script(home, text):
    path = home / "demo-shell"
    path.write_text(text if text.startswith("#!") else "#!/bin/sh\n" + text)
    path.chmod(0o700)
    return str(path)


FILMS = {"tab-transfer": tab_transfer, "tab-pane-tab": tab_pane_tab, "rubber-band": rubber_band, "adaptive-zoom-demo": adaptive_zoom}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("name", choices=FILMS)
    parser.add_argument("--output", type=Path, required=True, help="A new folder for the take")
    args = parser.parse_args()
    folder = args.output.resolve()
    folder.mkdir(parents=True)
    home = Path("/tmp") / f"gft-film-{os.getpid()}"
    home.mkdir(mode=0o700)
    try:
        take = FILMS[args.name](folder, home)
    finally:
        shutil.rmtree(home)
    if not take.passed:
        sys.exit("The take failed: " + "; ".join(text for ok, text in take.checks if not ok))
    OUT.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(folder / "footage.mp4", OUT / f"{args.name}.av1.mp4")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", folder / "footage.mp4", "-c:v", "libx264", "-preset", "slow", "-crf", "18",
                    "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-an", OUT / f"{args.name}.mp4"], check=True)
    print(OUT / f"{args.name}.mp4", f"({take.camera.repeated} of {take.camera.frames} frames repeated)")


if __name__ == "__main__":
    main()
