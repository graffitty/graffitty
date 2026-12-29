"""Measure a line of actual terminal glyphs during both halves of Cmd+B."""
import time
from PIL import ImageChops
from _pictures import server_held

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}


def ink(picture):
    red, green, blue, _ = picture.split()
    return ImageChops.subtract(ImageChops.darker(red, blue), green).point(lambda v: 255 if v > 120 else 0).getbbox()


def play(t):
    t.set_world("flat-2d")
    t.double_click(t.find("dock-sidebar-edge-0").at())
    t.settle()
    pane = str(t.state()["pane"])
    t.run(r"clear; printf '\033[38;2;255;0;255mGLYPH-%d-WMWM\033[0m\n' 42", expect="GLYPH-42")
    initial = t.settle()
    t.need(initial["area"][0] > 200, "The sidebar is wide")
    before = t.capture(draw=True)
    first = ink(before)
    t.need(first, "The line is painted")
    width, height = first[2] - first[0], first[3] - first[1]
    columns = initial["panes"][pane]["columns"]
    for action in ("hide", "show"):
        t.say(f"Cmd+B to {action} the panels")
        t.keys("cmd+b")
        samples = []
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            picture = t.capture(draw=True)
            state = t.state()
            samples.append((time.monotonic(), ink(picture), picture))
            if (state["area"][0] == 0) == (action == "hide") and "slide" not in state["moving"] and len(samples) > 2:
                if (action == "show" and samples[-1][1] == first) or (action == "hide" and state["view"]["x"] < 1):
                    break
        end = t.settle()
        final = t.capture(draw=True)
        samples.append((time.monotonic(), ink(final), final))
        t.need(all(box for _, box, _ in samples), "The terminal line never disappears")
        t.check(all(abs(r - l - width) <= 2 and abs(b - y - height) <= 2 for _, (l, y, r, b), _ in samples),
                f"The glyphs stay {width} by {height} pixels across {len(samples)} pictures")
        now = end["panes"][pane]["columns"]
        t.check(now > columns if action == "hide" else now == columns, f"The terminal reflows to {now} columns")
        left = [box[0] for _, box, _ in samples]
        t.check(len(set(left)) >= 3, f"The edge moves through intermediate positions {left}")
        direction = 1 if action == "show" else -1
        t.check(all((b - a) * direction >= -1 for a, b in zip(left, left[1:])), "The line follows the edge without reversing")
        if action == "show":
            span = first[0] - left[0]
            late = [at for at, box, _ in samples if box[0] >= first[0] - span * .4 and box[0] < first[0] - 1]
            t.check(len(late) > 1 and late[-1] - late[0] > .14, "Showing slows over the last 40 percent")
        for i in (len(samples) // 2, len(samples) - 1):
            name = f"{action}-{i}.png"
            samples[i][2].convert("RGB").save(t.folder / name)
            t.shots.append(name)

    t.double_click(t.find("dock-sidebar-edge-0").at())
    t.settle()
    t.ask("resize", width=820, height=420)
    t.wait(lambda: t.state()["size"] == [820, 420], "Use a smaller surface for the short hold")
    rail = t.settle()
    t.need(rail["area"][0] < 100, "Double click folds the sidebar")
    for attempt in range(3):
        if attempt:
            t.double_click(t.find("dock-sidebar-edge-0").at())
            t.need(t.settle()["area"] == rail["area"], "Restore the rail before sampling again")
        t.click("dock-sidebar-edge-0")
        folded = ink(t.capture(draw=True))
        t.need(folded, "The folded view shows the terminal line")
        with server_held(t):
            started = time.monotonic()
            t.press(clicks=2)
            t.release(clicks=2)
            # Poll painted origins. Reading back a full texture can itself
            # take longer than the 100 ms hold on a busy machine.
            held = {}
            while time.monotonic() - started < .085:
                frame = t.state()
                elapsed = time.monotonic() - started
                if .020 < elapsed < .100:
                    held[frame["frames"]] = frame["view"]["x"]
            stable = all(abs(x - rail["view"]["x"]) < 1 for x in held.values())
            t.wait(lambda: t.state()["view"]["x"] > rail["view"]["x"] + 10,
                   "The edge moves after the deadline even without a reply", 2)
        t.settle()
        if not stable or len(held) >= 2:
            break
        t.say(f"Only {len(held)} distinct frames during the hold on attempt {attempt + 1}")
    t.check(len(held) >= 2 and stable,
            f"Unfolding keeps the painted origin at the rail while waiting for layout ({list(held.values())})")
    final = t.settle()
    t.check(final["panes"][pane]["columns"] < rail["panes"][pane]["columns"]
            and final["area"][0] == initial["area"][0], "The unfolded terminal reaches its final width")
