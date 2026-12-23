"""Cursor trails, typing particles and the typing camera, chosen in the Effects
dialog. Ported from Windows replays: Windows itself is not covered."""
import sys
import time
from pathlib import Path

from _tty import Tty

sys.path.append(str(Path(__file__).parents[1] / "terminal-appearance"))
from _form import Form, mask  # noqa: E402

STILL = '''[effects]
disabled = ["camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof", "sheet.curvature", "sheet.ripple", "sheet.splash", "sheet.gloss", "sheet.shadow", "lighting", "pane_zoom"]
'''
# The camera, but neither its lean and drift nor the sheet's own motion.
CAMERA = '''[terminal]
cursor_color = "#ff0000"
cursor_blink = "off"
[effects]
disabled = ["camera.tilt", "camera.drift", "camera.shake", "camera.dof", "sheet.curvature", "sheet.ripple", "sheet.splash", "sheet.gloss", "sheet.shadow", "lighting", "pane_zoom"]
'''
SETUP = {"client": STILL}
FIELDS = ["count", "scale", "delay", "fast_decay", "slow_decay", "across", "down", "smear_color", "blaze_duration",
          "blaze_color", "blaze_accent", "lightning_duration", "core_color", "glow_color", "jaggedness", "core_width",
          "glow_width", "intensity", "maximum", "adaptive_in", "adaptive_out", "rise", "hold", "decay", "pane_zoom", "blur_color"]


class Effects(Form):
    def __init__(self, t):
        super().__init__(t, "Effects…", FIELDS)

    def text(self, row):
        index = self.rows.index(row)
        if index != self.active:
            self.t.click(self.show(f"effect-field-{index}"))
            self.active = index
            self.t.settle()
        return self.t.state()["editor"]["text"]

    def choose(self, *names):
        for name in names:
            self.t.click(self.show(name))
        return self


def configure(t, *choices, **values):
    with Effects(t) as form:
        message = form.choose(*choices).set(**values).apply()
        t.need(message == "Effects applied to this window.", f"Effects takes {', '.join(choices)} ({message})")
    t.move(2, t.state()["size"][1] / 2)


def watch(t, act, seconds):
    """Pictures of the next `seconds`."""
    pictures, end = [], time.monotonic() + seconds
    act()
    while time.monotonic() < end:
        pictures.append(t.capture())
    return pictures


def controls(t):
    t.say("The Effects dialog refuses impossible values")
    with Effects(t) as form:
        t.shot("dialog-top")
        message = form.set(count="-1").apply()
        t.check(message != "Effects applied to this window.", f"A negative particle count is refused ({message})")
        form.set(count="6").choose("Typing zoom").set(intensity="1.5")
        message = form.apply()
        t.check("intensity" in message, f"So is a camera intensity over 1 ({message})")
        t.shot("refused")
    with Effects(t) as form:
        t.check(form.text("count") == "6", "The refused count changed nothing")
        form.choose("Typing zoom").set(intensity="0.5", maximum="2", rise="0.1", hold="0.6", decay="0.25")
        t.check(form.apply() == "Effects applied to this window.", "Good values are accepted")
        form.set(count="12")
    with Effects(t) as form:
        t.check([form.text(row) for row in ("count", "intensity", "maximum", "hold")] == ["6", "0.5", "2", "0.6"],
                "The dialog keeps what was applied, and not what was cancelled")
        t.click(form.show("effect-field-24"))
        t.shot("dialog-bottom")


def trails(t, tty):
    t.say("Move the cursor with each trail")
    region = tty.box(0, 0, 100, 25)
    peaks = {}
    for style in ("Smear", "Blaze", "Lightning"):
        configure(t, style, "None", count="24", scale="2", delay="3", blaze_duration="0.5", lightning_duration="0.5")
        tty.write("\x1b[2J\x1b[2 q\x1b[11;31H")
        time.sleep(1.2)  # This trail itself ends unseen.
        rest = t.shot(f"{style.lower()}-rest")
        # A trail lasts a few frames of real time: a busy Mac can miss all of them.
        for attempt in range(5):
            tty.write("\x1b[5;5H")
            time.sleep(1.2)
            pictures = watch(t, lambda: tty.send("\x1b[11;31H"), 1.5)
            best = max(pictures, key=lambda p: t.changed(rest, tty.box(8, 4, 21, 6), p))
            between = t.changed(rest, tty.box(8, 4, 21, 6), best)
            if between > .004:
                break
            tty.sync()
        best.convert("RGB").save(t.folder / f"{style.lower()}-peak.png")
        t.shots.append(f"{style.lower()}-peak.png")
        t.check(between > .004, f"{style} draws a trail between the two places ({between:.1%} of the way changes)")
        t.soon(lambda: t.changed(rest, region) == 0, f"{style} leaves nothing behind")
        peaks[style] = t.pixels(best, tty.box(4, 4, 27, 7))
        tty.sync()
    names = list(peaks)
    for i, a in enumerate(names):
        for b in names[i + 1:]:
            one, two = peaks[a].getdata(), peaks[b].getdata()
            t.check(sum(max(abs(m - n) for m, n in zip(p, q)) > 40 for p, q in zip(one, two)) > 300, f"{a} and {b} look different")
    tty.write("\x1b[5;5H")
    time.sleep(1.2)
    tty.write("\x1b[?25l")
    time.sleep(1.2)
    rest = t.capture()
    pictures = watch(t, lambda: tty.send("\x1b[15;41H"), .8)
    t.check(not any(t.changed(rest, region, p) for p in pictures), f"A hidden cursor draws no trail (in {len(pictures)} pictures)")
    tty.sync()
    tty.write("\x1b[?25h\x1b[11;31H")


def particles(t, tty):
    t.say("Type with each kind of particle")
    region = tty.box(0, 0, 100, 25)
    looks = {}
    since = len(tty.received)
    for preset in ("Dots", "Fireworks", "Flames", "Glitter", "Sparks"):
        configure(t, "Off", preset, count="24", scale="2")
        t.settle()
        rest = t.capture()
        pictures = watch(t, lambda: t.type("x"), .8)
        best = max(pictures, key=lambda p: t.changed(rest, region, p))
        best.convert("RGB").save(t.folder / f"particles-{preset.lower()}.png")
        t.shots.append(f"particles-{preset.lower()}.png")
        near, far = t.changed(rest, tty.box(20, 4, 22, 14), best), t.changed(rest, tty.box(80, 0, 20, 25), best)
        t.check(near > .0005 and far == 0, f"{preset} appear at the cursor ({near:.2%} there changes)")
        t.soon(lambda: t.changed(rest, region) == 0, f"{preset} go away completely", 6)
        looks[preset] = t.pixels(best, tty.box(20, 4, 22, 14)).tobytes()
    t.check(len(set(looks.values())) == 5, "Each kind has its own look")
    configure(t, "Off", "None")
    t.settle()
    rest = t.capture()
    pictures = watch(t, lambda: t.type("x"), .5)
    drawn = [p for p in pictures if t.changed(rest, region, p)]
    if drawn:
        rest.convert("RGB").save(t.folder / "none-rest.png")
        drawn[0].convert("RGB").save(t.folder / "none-typed.png")
    t.check(not drawn, f"None draws nothing ({len(drawn)} of {len(pictures)} pictures differ)")
    tty.got("xxxxxx", "The program gets the typed letters and nothing else", since)


def around(picture, area, t):
    """How far right the red cursor is, and the leftmost and rightmost spark."""
    crop, scale = t.pixels(picture, area), picture.width / t.state()["size"][0]
    red = [x for x, _ in mask(crop, 0)]
    glow = [i % crop.width for i, p in enumerate(crop.getdata()) if min(p) > 150]
    return (min(red) + max(red)) / 2 / scale if red else None, (min(glow) / scale, max(glow) / scale) if len(glow) >= 40 else None


def camera(t, tty):
    t.say("The typing camera")
    configure(t, "Off", "None", "Typing zoom", intensity="0.5", maximum="2", rise="0.1", hold="0.6", decay="0.25")
    marks = {2: (22, 6), 1: (40, 16)}  # Blue and green cells, either side of the cursor.
    tty.write("\x1b[2J\x1b[2 q" + "".join(f"\x1b[{r + 1};{c + 1}H\x1b[48;2;{color}m  \x1b[0m" for (c, r), color in zip(marks.values(), ("0;0;255", "0;255;0")))
              + "\x1b[2;3HTyping camera acceptance\x1b[11;31H", "acceptance")
    time.sleep(1.5)
    t.settle()

    def look(picture):
        """The centres of both marks and of the red cursor, in points."""
        scale, found = picture.width / t.state()["size"][0], {}
        for name, channel in (("blue", 2), ("green", 1), ("cursor", 0)):
            spot = mask(t.pixels(picture, area), channel)
            if not spot:
                return None
            xs, ys = [x for x, _ in spot], [y for _, y in spot]
            found[name] = (min(xs) + max(xs) + 1) / 2 / scale, (min(ys) + max(ys) + 1) / 2 / scale
        return found
    left, top, width, height = t.find(f"terminal-surface-{tty.pane}").bounds
    area = [left, top, width - 14, height]
    before = t.shot("camera-rest")
    rest = look(before)
    since = len(tty.received)
    pictures = watch(t, lambda: t.type("x"), 1.8)
    seen = [(picture, spots) for picture in pictures if (spots := look(picture))]
    span = lambda spots, axis: spots["green"][axis] - spots["blue"][axis]
    zooms = [span(spots, 0) / span(rest, 0) for _, spots in seen]
    top_zoom = max(zooms)
    best, spots = seen[zooms.index(top_zoom)]
    best.convert("RGB").save(t.folder / "camera-peak.png")
    t.shots.append("camera-peak.png")
    t.check(abs(top_zoom - 1.5) < .02, f"Half intensity of a zoom of 2 magnifies 1.5 times ({top_zoom:.3f})")
    t.check(abs(span(spots, 1) / span(rest, 1) - top_zoom) < .02, "By the same amount up and across")
    error = 0
    for _, spots in seen:
        for axis in (0, 1):
            part = (rest["cursor"][axis] - rest["blue"][axis]) / span(rest, axis)
            zoom = span(spots, axis) / span(rest, axis)
            error = max(error, abs(spots["blue"][axis] + part * span(spots, axis) - spots["cursor"][axis]) / zoom)
    t.check(error < .75, f"The cursor keeps its place in the text in all {len(seen)} pictures (off by {error:.2f} points at most)")
    t.settle()
    t.soon(lambda: t.changed(before, area) == 0, "After the hold and the decay the view is as before")
    t.shot("camera-after")
    tty.got("x", "The program gets the one letter", since)

    t.say("Sparks under the typing camera")
    tty.write("\x1b[2J\x1b[11;31H")
    configure(t, "Off", "Sparks", count="24", scale="2")
    t.settle()
    time.sleep(1.2)
    still = around(t.capture(), area, t)[0]
    pictures, start = [], time.monotonic()
    t.type("x")
    while time.monotonic() < start + .9:
        picture = t.capture()
        pictures.append((time.monotonic() - start, picture))
    # Later only a few sparks are left, and where those are is chance.
    early = [(p, *around(p, area, t)) for when, p in pictures if when < .3]
    early = [(p, cursor, sparks) for p, cursor, sparks in early if cursor and sparks and abs(cursor - still) > 40]
    if t.check(early, "Sparks show while the camera has moved"):
        early[-1][0].convert("RGB").save(t.folder / "camera-sparks.png")
        t.shots.append("camera-sparks.png")
        t.check(all(sparks[0] < cursor < sparks[1] for _, cursor, sparks in early),
                f"They fly to both sides of the cursor ({[(round(c), [round(x) for x in s]) for _, c, s in early]})")


def isolation(t, tty):
    t.say("A trail stays in its pane and its window")
    configure(t, "Lightning", "None", lightning_duration="0.5")
    tty.write("\x1b[2J\x1b[2 q\x1b[5;5H")
    time.sleep(1.2)
    other = t.split(tty.pane)
    t.settle()
    pane = lambda p: t.find(f"terminal-surface-{p}").bounds
    t.click(tty.cell(20, 20))
    t.settle()
    time.sleep(1.2)
    rest = t.capture()
    pictures = watch(t, lambda: tty.send("\x1b[11;31H"), .6)
    t.check(max(t.changed(rest, tty.box(8, 4, 21, 6), p) for p in pictures) > .004, "The first pane has a trail")
    t.check(not any(t.changed(rest, pane(other), p) for p in pictures), "The second pane shows none of it")
    tty.sync()
    time.sleep(1.2)
    before = t.capture()
    tty.send("\x1b[5;5H")
    pictures = watch(t, lambda: t.click(t.find(f"terminal-surface-{other}").at(.5, .7)), .8)
    gap = pane(tty.pane)[0] + pane(tty.pane)[2] * .7, pane(tty.pane)[1] + 40, pane(tty.pane)[2] * .3, pane(tty.pane)[3] * .6
    t.check(not any(t.changed(before, gap, p) for p in pictures), "Changing the pane draws no trail across to the other cursor")
    tty.sync()
    t.settle()
    time.sleep(1.2)
    rest = t.capture()
    pictures = watch(t, lambda: tty.send("\x1b[16;21H"), .8)
    way = max(t.changed(rest, tty.box(6, 6, 13, 8), p) for p in pictures)
    t.check(way == 0, f"Output in the pane without the keyboard draws no trail ({way:.1%})")
    tty.sync()

    first = t.windows()[0]["id"]
    t.action("NewWindow")
    t.wait(lambda: len(t.windows()) == 2, "A second window opens")
    second = next(w["id"] for w in t.windows() if w["id"] != first)
    t.window = second
    t.wait(lambda: t.state()["ready"], "It has a terminal", 20, quiet=True)
    t.settle()
    t.window = first
    t.ask("activate")
    t.click(tty.cell(20, 20))
    t.settle()
    time.sleep(1.5)
    rest = t.capture()
    t.window = second
    other_rest = t.capture()
    t.window = first
    trail, stray = [], []

    def both():
        end = time.monotonic() + .8
        tty.send("\x1b[5;5H")
        while time.monotonic() < end:
            trail.append(t.capture())
            t.window = second
            stray.append(t.capture())
            t.window = first
    both()
    t.check(max(t.changed(rest, tty.box(6, 6, 13, 8), p) for p in trail) > .004, "The first window has a trail")
    x, y, w, h = t.state()["area"]
    t.check(not any(t.changed(other_rest, (x, y, w, h), p) for p in stray), "The other window shows none of it")
    t.window = second
    t.shot("other-window")
    t.window = first
    tty.sync()


def play(t):
    controls(t)
    tty = Tty(t)
    trails(t, tty)
    particles(t, tty)
    t.relaunch(client=CAMERA)
    camera(t, tty)
    t.relaunch(client=STILL)
    isolation(t, tty)
    tty.finish()
