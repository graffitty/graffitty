import sys
import time

BELL = '[effects]\nprofile = "off"\n[terminal]\naudible_bell = false\nvisual_bell_duration_ms = 2000\nvisual_bell_color = "#ff0000{:02x}"\n'
SETUP = {"client": BELL.format(255)}
PROBE = r"""import sys, termios, tty
old, bells = termios.tcgetattr(0), 0
tty.setraw(0)
try:
    sys.stdout.write("\x1b[2J\x1b[H\x1b[?25lBELL_READY"); sys.stdout.flush()
    while (key := sys.stdin.read(1)) != "q":
        if key == "b":
            bells += 1
            sys.stdout.write(f"\a\x1b[3;1Hrung {bells}\x1b[K")
        if key == "c":
            sys.stdout.write("\x1b[6;10H\x1b[?25h\x1b[5 q")
        sys.stdout.flush()
finally:
    sys.stdout.write("\x1b[?25h\x1b[0 q"); sys.stdout.flush()
    termios.tcsetattr(0, termios.TCSADRAIN, old)
"""


def play(t):
    pane = t.state()["pane"]
    pid, rung = t.pid(pane), 0
    probe = t.home / "probe.py"
    probe.write_text(PROBE)

    def color():
        """The average colour of an empty part of the terminal."""
        x, y = t.find(f"terminal-surface-{pane}").at(.6, .6)
        data = list(t.pixels(t.capture(draw=True), (x - 8, y - 8, 16, 16)).convert("RGB").getdata())
        return [sum(c[i] for c in data) / len(data) for i in range(3)]

    def ring(label, alpha):
        nonlocal rung
        t.say(f"Ring the bell: {label}")
        t.settle(30)
        base = color()
        t.shot(f"{label}-before")
        rung += 1
        started = time.monotonic()
        t.keys("b")
        t.wait(lambda: f"rung {rung}" in t.text(pane), "The program rings", quiet=True)
        seen = []  # Time and redness of every look until it is long over.
        shots = {"peak": 0., "middle": 1.}
        while (now := time.monotonic() - started) < 2.6:
            seen.append((now, color()[0] - base[0]))
            for name, at in list(shots.items()):
                if now >= at:
                    t.shot(f"{label}-{name}")
                    del shots[name]
        after = color()
        t.shot(f"{label}-after")
        t.check(max(abs(a - b) for a, b in zip(after, base)) < 1.3, "The picture afterwards is as before")
        peak_at, peak = max(seen, key=lambda s: s[1])
        middle = min(seen, key=lambda s: abs(s[0] - 1.1))[1]
        if not alpha:
            t.check(max(abs(red) for _, red in seen) < 1.3, "A bell with no opacity changes nothing")
            return 0
        t.check(peak > middle + 5 > 10, f"The red tint fades over its two seconds ({peak:.0f}, then {middle:.0f})")
        # The tint is blended in linear light; pictures hold sRGB values.
        linear = lambda v: v / 255 / 12.92 if v <= 10 else ((v / 255 + .055) / 1.055) ** 2.4
        return (linear(base[0] + peak) - linear(base[0])) / (1 - linear(base[0])) / (1 - peak_at / 2)  # Undo its fading so far.

    def start(client):
        if client:
            t.type("q")
            t.relaunch(client)
        t.type(f"'{sys.executable}' {probe}", enter=True)
        t.wait(lambda: "BELL_READY" in t.text(pane), "The raw terminal program runs", quiet=True)

    start(None)
    opaque = ring("opaque", 255)
    rung = 0
    start(BELL.format(64))
    quarter = ring("quarter", 64)
    t.check(opaque > .8 and abs(quarter / opaque - .25) < .08, f"A quarter of the opacity gives a quarter of the tint ({opaque:.2f}, {quarter:.2f})")
    rung = 0
    start(BELL.format(0))
    ring("zero", 0)

    t.say("Over the Bistro scene")
    t.type("q")
    t.relaunch(BELL.format(64) + 'cursor_color = "#ff0000"\ncursor_blink = "on"\ncursor_blink_interval_ms = 1000\n')
    t.open_bistro()
    rung = 0
    start(None)
    scene = t.pixels(t.capture(), t.find(f"terminal-surface-{pane}").bounds).convert("L").getextrema()
    t.check(scene[1] - scene[0] > 30, "The scene shows through the terminal")
    ring("translucent", 64)

    t.say("The cursor blinks at the interval that was set")
    t.set_world("flat-2d")
    t.settle(30)
    t.keys("c")
    grid, box = t.state()["panes"][str(pane)], t.find(f"terminal-surface-{pane}").bounds
    cell = box[2] / grid["columns"], box[3] / grid["rows"]
    area = box[0] + 9 * cell[0] - 1, box[1] + 5 * cell[1], cell[0] + 2, cell[1]
    red = lambda: sum(r > 178 and g < 64 and b < 64 for r, g, b in t.pixels(t.capture(draw=True), area).convert("RGB").getdata()) > 5
    t.wait(red, "The red bar cursor shows", quiet=True)
    changes, shown, started = [], True, time.monotonic()
    while time.monotonic() - started < 5.5:
        if red() != shown:
            shown = not shown
            changes.append(time.monotonic())
        time.sleep(.01)
    steps = [b - a for a, b in zip(changes, changes[1:])]
    t.check(len(steps) >= 3 and all(abs(step - 1) < .2 for step in steps), f"It is visible for one second and hidden for one ({[round(s, 2) for s in steps]})")
    t.check(t.pid(pane) == pid, "The shell is the same throughout")
    t.type("q")
