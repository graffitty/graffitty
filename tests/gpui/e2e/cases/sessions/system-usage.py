"""The Sessions panel shows what the server's whole computer uses, on a second
line under its name. The whole two-line row is one button.

GPUI only: it has no shared scenario.

Not covered: the readings themselves, which `graffitty-resource-monitor` tests
against this computer, and computers other than this one."""
import time


SETUP = {"client": '[effects]\nprofile = "off"\n', "server_config": "[system_usage]\nrefresh_seconds = 1\n"}
SERVER = "server-shared://local"


def play(t):
    t.say("Find this computer in the Sessions panel")
    panel = t.wait(lambda: next((n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions"), None),
                   "The Sessions panel is open", quiet=True)
    if t.find(panel).bounds[2] < 150:
        t.click("dock-sidebar-edge-0", clicks=2)  # Widens the folded panels, which show less.
        t.settle()
    keys = lambda: [n for n, _ in t.state()["hits"]["panels"][panel]["hits"]]
    readings = [f"system-{name}-shared://local" for name in ("battery", "cpu", "gpu", "memory")]
    t.wait(lambda: all(key in keys() for key in readings), "It has battery, CPU, GPU and memory readings")
    header = t.button(panel, SERVER)
    x, y, w, h = header.bounds
    zoom = h / 46
    boxes = [t.button(panel, key).bounds for key in readings]
    t.check(all(bx >= x and bx + bw <= x + w and by >= y + 28 * zoom - 1 and by + bh <= y + h + 1 for bx, by, bw, bh in boxes),
            "All four fit under the name, inside the same row")
    area = [min(b[0] for b in boxes), min(b[1] for b in boxes), max(b[0] + b[2] for b in boxes) - min(b[0] for b in boxes), boxes[0][3]]
    t.move((x + w / 2, y + h + 200))
    before = t.picture()
    t.shot("readings")
    t.wait(lambda: t.changed(before, area, by=3), "The readings change on their own", 20)

    t.say("Point at the second line")
    empty = [x + w - 14 * zoom, y + h - 12 * zoom, 8 * zoom, 6 * zoom]
    name = [x + w * .6, y + 3 * zoom, 8 * zoom, 4 * zoom]
    still = t.picture()
    t.move(t.button(panel, readings[1]))
    t.soon(lambda: t.changed(still, empty, by=3) and t.changed(still, name, by=3), "Both lines light up as one row")
    t.shot("tooltip")
    t.move(t.button(panel, readings[3]))
    time.sleep(1)
    t.shot("memory-tooltip")

    t.say("Click the second line")
    rows = lambda: [k for k in keys() if k.startswith("session-shared://local-")]
    t.check(rows(), "The sessions are listed")
    t.click(t.button(panel, readings[1]))
    t.wait(lambda: not rows(), "They fold away")
    t.click(t.button(panel, SERVER))
    t.wait(rows, "A click on the name line opens them again")
